//! Zero-Airspace Watch Stage + Pure-Rust NSH Player HUD + Integrated Player Enhancement Suite:
//! Pure-native `libmpv` Direct2D surface (`ecclesia.video-surface`, zero WebView2/Chromium),
//! true edge-to-edge OS Fullscreen mode (`F`/`F11`/double-click), generous scaled desktop HUD
//! controls (`hud-foreground` >= 13.7:1 AAA), full Quality / Audio Track / Captions & External
//! Subtitles / Precision A-B Loop / SponsorBlock Submit & Vote / Share & QR SVG / Per-Channel
//! Override popovers, Storyboard hover sprite preview + Most-Replayed heatmap seekbar,
//! Autoplay Next countdown & `VideoPlayability` banners, synced active-row 3-tier Chapters,
//! Transcript & persistent editable Study Notes, Live Chat / VOD Replay, paginated threaded
//! Comments with clickable timestamps, and real `libmpv` Stats for Nerds.

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::{
    AUDIO_EQ_BAND_FREQS_HZ, AudioEqPreset, ChannelFilterOverride, Comment, ControlBarPlacement,
    DownloadKind, EnhancementBarControls, FilterSurface, HdrToneMappingMode, HeatmapBucket,
    MediaQuality, MuteMode, PlaybackState, PlayerEngineKind, ProxyInstanceProtocol,
    SponsorCategory, SponsorVoteKind, StreamFormatMode, SubtitleAlignX, SubtitleAlignY,
    SubtitleAssOverride, SubtitleBorderStyle, SubtitleStylePreset, UiLayoutStyle,
    VideoFilterPreset, VideoPlayability, VideoRotation, VideoUpscalePreset, ViewingMode,
    WatchedProgressMode,
};
use ecclesia_tube_downloads::ClipExportFormat;
use ecclesia_tube_enrich::{
    SponsorSubmissionAction, active_chapter_index as enrich_active_chapter_index, video_hash_prefix,
};
use ecclesia_tube_extract::LiveChatMode;
use ecclesia_tube_platform::list_installed_system_fonts;
use ecclesia_tube_player::preset_display_name;
use ecclesia_tube_player_win::{SurfaceMetrics, VIDEO_SURFACE_COMPONENT_NAME};
use nsh_base::{button, theme, tooltip};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use nsh_core::{AccessibilityActionDef, JsonValue};

use crate::state::{AppStore, CommentsSort, EnhancementPopover, SettingsCategory, WatchDrawerTab};
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, format_compact_count, format_display_title,
    format_duration, ui_badge, ui_borderless_icon_tooltip_button,
    ui_borderless_icon_tooltip_button_scaled, ui_button, ui_empty_state, ui_hud_chip,
    ui_icon_tooltip_button, ui_input, ui_pill_hud_icon_button, ui_pill_toggle, ui_progress_bar,
    ui_scaled_hud_icon_button, ui_separator, ui_slider, ui_soft_pill_button, ui_solid_pill_button,
    ui_surface, ui_switch, ui_timestamp_pill,
};
use crate::ui::i18n::is_rtl;
use crate::ui::icons::{IconId, icon_svg, ui_icon};
use crate::ui::motion::MOTION_INSTANT_MS;
use crate::ui::theme::{adaptive_color_from_hex, sponsor_token_key};

/// Active tab inside the Cinema Modern `"In this video"` right-drawer card.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ModernInVideoTab {
    Chapters,
    Transcript,
    Notes,
    LiveChat,
    Comments,
}

/// Filter pill selection for the Cinema Modern Related recommendations stream.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RelatedFilter {
    All,
    FromChannel,
    Related,
}

/// View-scoped reactive UI state created once per [`watch_view`] mount so slider drags,
/// playback ticks, and metadata refreshes never reset local drafts or expanded threads.
#[derive(Clone, Copy)]
struct WatchUiState {
    active_chapter: Memo<Option<usize>>,
    active_cue: Memo<Option<usize>>,
    drawer_comments_active: Signal<bool>,
    ext_sub_path: Signal<String>,
    expanded_reply_ids: Signal<HashSet<String>>,
    editing_note_id: Signal<Option<String>>,
    editing_note_draft: Signal<String>,
    player_gear_open: Signal<bool>,
    more_actions_open: Signal<bool>,
    in_video_card_open: Signal<bool>,
    in_video_tab: Signal<ModernInVideoTab>,
    queue_card_expanded: Signal<bool>,
    related_filter: Signal<RelatedFilter>,
    watch_viewport_h: Signal<f32>,
    stage_container_w: Signal<f32>,
    measured_stage_w: Signal<f32>,
    measured_stage_h: Signal<f32>,
    center_tools_expanded: Signal<bool>,
    center_overflow_open: Signal<bool>,
    hud_bottom_hovered: Signal<bool>,
    sub_font_search: Signal<String>,
    installed_fonts: Signal<Vec<String>>,
    fonts_loading: Signal<bool>,
}

/// Memoized subset of [`ecclesia_tube_core::AppSettings`] affecting Watch metadata and comments,
/// preventing Volume, Audio Boost, Video Filter, Cinema Dim, or Icon Scale slider drags from
/// rebuilding comments, descriptions, or chapter buttons.
#[derive(Clone, Copy, PartialEq, Eq)]
struct WatchMetaPrefs {
    dearrow_titles_enabled: bool,
    dearrow_apply_on_watch_page: bool,
    return_dislikes_enabled: bool,
    calm_titles: bool,
    hide_view_counts: bool,
    hide_like_counts: bool,
    hide_sharing_actions: bool,
    hide_description: bool,
    hide_chapters: bool,
    hide_comments: bool,
    hide_comment_likes: bool,
    hide_comment_avatars: bool,
    hide_uploader_names: bool,
    hide_unsubscribe_button: bool,
    disable_channel_links: bool,
    comments_beside_video: bool,
    watched_progress_mode: WatchedProgressMode,
}

/// Memoized subset of [`ecclesia_tube_core::AppSettings`] affecting Context Drawer tabs and items.
#[derive(Clone, Copy, PartialEq, Eq)]
struct WatchDrawerPrefs {
    hide_chapters: bool,
    chapters_beside_video: bool,
    hide_live_chat: bool,
    hide_recommendations: bool,
    hide_comments: bool,
    comments_beside_video: bool,
    hide_comment_likes: bool,
    hide_comment_avatars: bool,
    hide_uploader_names: bool,
    hide_view_counts: bool,
}

/// Renders the Watch stage alongside its Player Enhancement Bar, anchored popovers, and Context
/// Drawer (in either `CinemaModern` default or `ClassicDesktop` style), or a pure edge-to-edge
/// 100% viewport video stage when true OS Fullscreen mode is active.
pub(crate) fn watch_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let has_video = computed(move || store.watch_video.with(Option::is_some));
    let is_fullscreen = computed(move || store.is_fullscreen());
    let is_cinema_modern = computed(move || store.ui_layout_style() == UiLayoutStyle::CinemaModern);
    let is_wide_stage = computed(move || {
        matches!(
            store.viewing_mode.get(),
            ViewingMode::Theatre | ViewingMode::FullWindow
        ) || store
            .settings
            .with(|s| s.appearance.full_width_watch_layout)
    });
    let ui_state = WatchUiState {
        active_chapter: computed(move || store.active_chapter_index()),
        active_cue: computed(move || store.active_transcript_cue_index()),
        drawer_comments_active: signal(false),
        ext_sub_path: signal(String::new()),
        expanded_reply_ids: signal(HashSet::new()),
        editing_note_id: signal(None),
        editing_note_draft: signal(String::new()),
        player_gear_open: signal(false),
        more_actions_open: signal(false),
        in_video_card_open: signal(true),
        in_video_tab: signal(ModernInVideoTab::Chapters),
        queue_card_expanded: signal(false),
        related_filter: signal(RelatedFilter::All),
        watch_viewport_h: signal(800.0),
        stage_container_w: signal(1080.0),
        measured_stage_w: signal(1080.0),
        measured_stage_h: signal(468.0),
        center_tools_expanded: signal(true),
        center_overflow_open: signal(false),
        hud_bottom_hovered: signal(false),
        sub_font_search: signal(String::new()),
        installed_fonts: signal(if store.is_in_memory {
            vec![
                "Arial".to_owned(),
                "Calibri".to_owned(),
                "Georgia".to_owned(),
                "Inter".to_owned(),
                "Segoe UI".to_owned(),
                "Times New Roman".to_owned(),
                "Verdana".to_owned(),
            ]
        } else {
            Vec::new()
        }),
        fonts_loading: signal(!store.is_in_memory),
    };
    if !store.is_in_memory {
        let fonts_sig = ui_state.installed_fonts;
        let loading_sig = ui_state.fonts_loading;
        store.spawn_on_root(async move {
            let loaded = blocking(list_installed_system_fonts)
                .await
                .unwrap_or_default();
            fonts_sig.set(loaded);
            loading_sig.set(false);
        });
    }
    let meta_prefs = computed(move || {
        store.settings.with(|s| WatchMetaPrefs {
            dearrow_titles_enabled: s.enrichment.dearrow_titles_enabled,
            dearrow_apply_on_watch_page: s.enrichment.dearrow_apply_on_watch_page,
            return_dislikes_enabled: s.enrichment.return_dislikes_enabled,
            calm_titles: s.distraction.calm_titles,
            hide_view_counts: s.distraction.hide_view_counts,
            hide_like_counts: s.distraction.hide_like_counts,
            hide_sharing_actions: s.distraction.hide_sharing_actions,
            hide_description: s.distraction.hide_description,
            hide_chapters: s.distraction.hide_chapters,
            hide_comments: s.distraction.hide_comments,
            hide_comment_likes: s.distraction.hide_comment_likes,
            hide_comment_avatars: s.distraction.hide_comment_avatars,
            hide_uploader_names: s.parental.hide_uploader_names,
            hide_unsubscribe_button: s.parental.hide_unsubscribe_button,
            disable_channel_links: s.parental.disable_channel_links,
            comments_beside_video: s.appearance.comments_beside_video,
            watched_progress_mode: s.watched_progress_mode,
        })
    });
    let drawer_prefs = computed(move || {
        store.settings.with(|s| WatchDrawerPrefs {
            hide_chapters: s.distraction.hide_chapters,
            chapters_beside_video: s.appearance.chapters_beside_video,
            hide_live_chat: s.distraction.hide_live_chat,
            hide_recommendations: s.distraction.hide_recommendations,
            hide_comments: s.distraction.hide_comments,
            comments_beside_video: s.appearance.comments_beside_video,
            hide_comment_likes: s.distraction.hide_comment_likes,
            hide_comment_avatars: s.distraction.hide_comment_avatars,
            hide_uploader_names: s.parental.hide_uploader_names,
            hide_view_counts: s.distraction.hide_view_counts,
        })
    });

    dynamic(move || {
        if !has_video.get() {
            return ui_empty_state(
                IconId::Play,
                "No video loaded on Watch stage",
                "Pick any video from Search or Explore, or paste a video URL into the top bar.",
                palette_fn,
            )
            .into_element();
        }

        let modern_now = is_cinema_modern.get();

        // True edge-to-edge OS Fullscreen: video fills 100% of the monitor with translucent HUD.
        if is_fullscreen.get() {
            return view()
                .flex_1()
                .w_full()
                .h_full()
                .bg(move || {
                    theme()
                        .color("video-stage")
                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                })
                .child(render_player_stage(
                    store, true, false, ui_state, modern_now, true,
                ))
                .into_element();
        }

        let wide_now = is_wide_stage.get();
        let scroll_ref = store.watch_scroll_ref;

        let playability_slot = move || {
            dynamic(move || {
                let hide_ext = store
                    .settings
                    .with(|s| s.distraction.hide_external_platform_links);
                store.watch_video.with(|opt| {
                    opt.as_ref().and_then(|v| {
                        render_playability_banner(store, &v.playability, &v.summary.id, hide_ext)
                    })
                })
            })
        };

        let controls_bar_slot = move || {
            when(
                move || {
                    store.settings.with(|s| {
                        s.player.enhancements.show_enhancement_bar
                            && (!modern_now
                                || s.player.enhancements.control_bar_placement
                                    == ControlBarPlacement::BelowPlayer)
                    })
                },
                move || {
                    if modern_now {
                        render_cinema_modern_controls_bar(store, wide_now).into_element()
                    } else {
                        render_enhancement_bar(store).into_element()
                    }
                },
            )
        };

        let metadata_slot = move || {
            view()
                .relative()
                .child(dynamic(move || {
                    let prefs = meta_prefs.get();
                    store.watch_video.get().map(|v| {
                        if modern_now {
                            render_cinema_modern_metadata(store, &v, prefs, ui_state)
                        } else {
                            render_watch_metadata(store, &v, prefs, ui_state)
                        }
                    })
                }))
                .child(when(
                    move || {
                        store
                            .settings
                            .with(|s| s.player.enhancements.cinema.enabled)
                    },
                    move || render_cinema_dim_scrim(store),
                ))
        };

        let drawer_slot = move || {
            when(
                move || store.context_drawer_open.get(),
                move || {
                    view()
                        .flex_row()
                        .items_stretch()
                        .self_stretch()
                        .flex_shrink_0()
                        .child(render_drawer_splitter(store))
                        .child(
                            view()
                                .relative()
                                .self_stretch()
                                .w(move || Length::from(px(store.context_drawer_width_px.get())))
                                .overflow_hidden()
                                .child(dynamic(move || {
                                    let prefs = drawer_prefs.get();
                                    store.watch_video.get().map(|v| {
                                        if modern_now {
                                            render_cinema_modern_drawer(store, &v, prefs, ui_state)
                                        } else {
                                            render_context_drawer(store, &v, prefs, ui_state)
                                        }
                                    })
                                }))
                                .child(when(
                                    move || {
                                        store
                                            .settings
                                            .with(|s| s.player.enhancements.cinema.enabled)
                                    },
                                    move || render_cinema_dim_scrim(store),
                                )),
                        )
                },
            )
        };

        let watch_scroll = scroll()
            .flex_1()
            .min_w(px(0.0))
            .element_ref(&scroll_ref)
            .on_scroll(move |ev: &ScrollEvent| {
                let threshold = ui_state.measured_stage_h.get_untracked().max(240.0) + 24.0;
                let past = ev.offset.y.0 > threshold;
                if store.watch_scrolled_past_stage.get_untracked() != past {
                    store.watch_scrolled_past_stage.set(past);
                }
            });

        // Always dock the resizable right context drawer at the top-right beside the watch column
        // whenever open (in both Standard and Wide/Theater layouts) so it never drops below the
        // video stage leaving an empty void on the right. Closing the drawer gives 100% full width.
        let content = if wide_now && modern_now {
            view()
                .flex_1()
                .flex_row()
                .overflow_hidden()
                .child(
                    watch_scroll.child(
                        view()
                            .w_full()
                            .child(dynamic(move || {
                                let hide_ext = store
                                    .settings
                                    .with(|s| s.distraction.hide_external_platform_links);
                                store.watch_video.with(|opt| {
                                    opt.as_ref().and_then(|v| {
                                        render_playability_banner(
                                            store,
                                            &v.playability,
                                            &v.summary.id,
                                            hide_ext,
                                        )
                                        .map(|banner| view().px(px(20.0)).py_2().child(banner))
                                    })
                                })
                            }))
                            .child(render_player_stage(
                                store, false, true, ui_state, true, true,
                            ))
                            .child(
                                view()
                                    .px(px(20.0))
                                    .pt_3()
                                    .pb_6()
                                    .gap_3()
                                    .child(controls_bar_slot())
                                    .child(render_enhancement_popover(store, ui_state))
                                    .child(metadata_slot()),
                            ),
                    ),
                )
                .child(drawer_slot())
                .into_element()
        } else {
            view()
                .flex_1()
                .flex_row()
                .overflow_hidden()
                .child(
                    watch_scroll.child(
                        view()
                            .w_full()
                            .p_4()
                            .gap_3()
                            .child(playability_slot())
                            .child(render_player_stage(
                                store, false, wide_now, ui_state, modern_now, false,
                            ))
                            .child(controls_bar_slot())
                            .child(render_enhancement_popover(store, ui_state))
                            .child(metadata_slot()),
                    ),
                )
                .child(drawer_slot())
                .into_element()
        };

        view()
            .flex_1()
            .w_full()
            .h_full()
            .relative()
            .on_layout(move |bounds: &Bounds<Points>| {
                let h = bounds.size.height.0;
                if h.is_finite()
                    && h > 100.0
                    && (ui_state.watch_viewport_h.get_untracked() - h).abs() > 1.0
                {
                    ui_state.watch_viewport_h.set(h);
                }
            })
            .bg(move || {
                let (on, hex, opacity) = store.settings.with(|s| {
                    (
                        s.player.enhancements.cinema.enabled,
                        s.player.enhancements.cinema.backdrop_hex.clone(),
                        s.player.enhancements.cinema.backdrop_opacity,
                    )
                });
                if on {
                    adaptive_color_from_hex(&hex, opacity)
                } else {
                    theme().background
                }
            })
            .child(content)
            .into_element()
    })
}

/// Sleek `6 px` vertical drag splitter on the leading edge of the Watch Context Drawer.
/// Dragging left widens the drawer up to `640 px`; dragging right shrinks it down to `220 px`
/// (and dragging past `< 150 px` snaps to hide completely); double-clicking resets to `340 px`.
fn render_drawer_splitter(store: AppStore) -> impl IntoElement {
    let drag_start_w = stored(340.0_f32);
    let drag_start_page_x = stored(0.0_f32);
    let last_tap_ms = stored(0.0_f64);
    let did_double_click = stored(false);
    let dragging = signal(false);
    let hovered = signal(false);

    view()
        .w(px(6.0))
        .self_stretch()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .cursor(Cursor::EwResize)
        .accessible(true)
        .role(AccessibilityRole::Adjustable)
        .label("Resize Watch Context Drawer")
        .accessibility_actions(vec![
            AccessibilityActionDef {
                name: "increment".into(),
                label: None,
            },
            AccessibilityActionDef {
                name: "decrement".into(),
                label: None,
            },
        ])
        .on_accessibility_action(move |action: &str| {
            let cur = store.context_drawer_width_px.get_untracked();
            match action {
                "increment" => store.set_context_drawer_width(cur + 24.0),
                "decrement" => store.set_context_drawer_width(cur - 24.0),
                _ => {}
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .claim_touches(TouchClaim::on_start().ask(|req: &ClaimRequest| req.claim()))
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
            let cur_w = store.context_drawer_width_px.get_untracked();
            drag_start_w.replace(cur_w);
            drag_start_page_x.replace(e.page.x.0);
            let prev_ts = last_tap_ms.get();
            last_tap_ms.replace(e.timestamp);
            if prev_ts > 0.0 && (e.timestamp - prev_ts) < 350.0 {
                did_double_click.replace(true);
                dragging.set(false);
                store.reset_context_drawer_width();
            } else {
                did_double_click.replace(false);
                dragging.set(true);
            }
        })
        .on_responder_move(move |e: &ResponderEvent| {
            if did_double_click.get() {
                return;
            }
            let dx = e.page.x.0 - drag_start_page_x.get();
            let rtl = is_rtl(store.locale.get_untracked());
            let next_w = if rtl {
                drag_start_w.get() + dx
            } else {
                drag_start_w.get() - dx
            };
            store.set_context_drawer_width(next_w);
        })
        .on_responder_release(move |_: &ResponderEvent| {
            dragging.set(false);
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            dragging.set(false);
        })
        .child(
            view()
                .flex_1()
                .pointer_events(PointerEvents::None)
                .w(move || {
                    if hovered.get() || dragging.get() {
                        Length::from(px(2.0))
                    } else {
                        Length::from(px(1.0))
                    }
                })
                .bg(move || {
                    if hovered.get() || dragging.get() {
                        theme().primary
                    } else {
                        theme().border
                    }
                }),
        )
}

fn toggle_popover(store: AppStore, target: EnhancementPopover) {
    let mut opening = false;
    store.active_enhancement_popover.update(|p| {
        if *p == target {
            *p = EnhancementPopover::None;
        } else {
            *p = target;
            opening = true;
        }
    });
    if opening {
        match target {
            EnhancementPopover::ShareAndQr => store.refresh_share_qr(),
            EnhancementPopover::AudioTrackPicker => store.refresh_audio_output_devices(),
            _ => {}
        }
    }
}

fn render_playability_banner(
    store: AppStore,
    playability: &VideoPlayability,
    video_id: &ecclesia_tube_core::VideoId,
    hide_external_links: bool,
) -> Option<View> {
    let palette_fn = move || store.current_palette();
    let (badge_label, tone, detail_text, show_unlock, show_browser, show_retry) = match playability
    {
        VideoPlayability::Playable => return None,
        VideoPlayability::UpcomingPremiere { scheduled_unix } => {
            let msg = match scheduled_unix {
                Some(ts) => format_premiere_countdown(*ts),
                None => {
                    "Scheduled upcoming premiere. Playback starts when the broadcast goes live."
                        .to_owned()
                }
            };
            (
                "Upcoming Premiere",
                BadgeTone::Warning,
                msg,
                false,
                false,
                true,
            )
        }
        VideoPlayability::BlockedByParentalPolicy => (
            "Parental Controls",
            BadgeTone::Danger,
            "This video is restricted by your active Parental Controls policy.".to_owned(),
            true,
            false,
            false,
        ),
        VideoPlayability::Private => (
            "Private Video",
            BadgeTone::Warning,
            "This video is private or restricted and cannot be played anonymously.".to_owned(),
            false,
            !hide_external_links,
            true,
        ),
        VideoPlayability::MembersOnly => (
            "Members Only",
            BadgeTone::Warning,
            "Channel membership is required by the uploader to stream this video.".to_owned(),
            false,
            !hide_external_links,
            false,
        ),
        VideoPlayability::DrmProtected => (
            "DRM Protected",
            BadgeTone::Danger,
            "DRM-encrypted streams cannot be decoded locally in libmpv.".to_owned(),
            false,
            !hide_external_links,
            false,
        ),
        VideoPlayability::Unavailable { reason } => {
            let lower = reason.to_ascii_lowercase();
            let is_age = lower.contains("age")
                || lower.contains("sign in")
                || lower.contains("confirm your age");
            let label = if is_age {
                "Age-Restricted"
            } else {
                "Unavailable"
            };
            let detail = if reason.trim().is_empty() {
                "This video is currently unavailable for streaming.".to_owned()
            } else {
                reason.clone()
            };
            (
                label,
                BadgeTone::Danger,
                detail,
                false,
                !hide_external_links,
                true,
            )
        }
    };

    let vid_browser = video_id.clone();
    Some(
        view()
            .w_full()
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(move || match tone {
                BadgeTone::Danger => theme().destructive,
                _ => theme().color("warning").unwrap_or_else(|| theme().border),
            })
            .bg(move || theme().card)
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(icon_svg(IconId::AlertTriangle, palette_fn, "warning", 18.0))
                    .child(ui_badge(badge_label, tone))
                    .child(
                        text(detail_text)
                            .text_xs()
                            .text_color(move || theme().card_foreground),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(show_retry.then(move || {
                        ui_button(
                            "Reload",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                store.reload_watch_preserving_time();
                            },
                        )
                    }))
                    .child(show_unlock.then(move || {
                        ui_button(
                            "Parental Settings",
                            ButtonVariant::Primary,
                            ControlSize::Xs,
                            move || store.open_settings(SettingsCategory::Parental),
                        )
                    }))
                    .child(show_browser.then(move || {
                        let vid = vid_browser.clone();
                        ui_button(
                            "Open in Browser",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.open_video_in_browser(&vid),
                        )
                    })),
            ),
    )
}

fn render_cinema_dim_scrim(store: AppStore) -> impl IntoElement {
    button()
        .accessibility_label("Exit Cinema Dimming")
        .on_press(move || store.toggle_cinema_dimming())
        .absolute()
        .inset_0()
        .bg(move || {
            let (hex, opacity) = store.settings.with(|s| {
                (
                    s.player.enhancements.cinema.backdrop_hex.clone(),
                    s.player.enhancements.cinema.backdrop_opacity,
                )
            });
            adaptive_color_from_hex(&hex, opacity)
        })
}

fn render_player_stage(
    store: AppStore,
    is_fullscreen_stage: bool,
    wide_stage: bool,
    ui_state: WatchUiState,
    is_modern: bool,
    edge_to_edge_theater: bool,
) -> View {
    let palette_fn = move || store.current_palette();
    let engine_memo = computed(move || store.playback.with(|p| p.engine));
    let is_playing_memo = computed(move || {
        store
            .playback
            .with(|p| matches!(p.state, PlaybackState::Playing))
    });
    let show_native_surface = computed(move || {
        store.libmpv_available.get() && !matches!(engine_memo.get(), PlayerEngineKind::External)
    });
    let stage_aspect_memo = computed(move || {
        store.native_telemetry.with(|t| match (t.width, t.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                (w as f32 / h as f32).clamp(4.0 / 3.0, 21.0 / 9.0)
            }
            _ => 16.0 / 9.0,
        })
    });
    let hud_auto_hide_memo =
        computed(move || store.settings.with(|s| s.player.enhancements.hud_auto_hide));
    let hud_revealed = computed(move || {
        if is_fullscreen_stage {
            return store.fullscreen_hud_visible.get()
                || (!hud_auto_hide_memo.get() && !is_playing_memo.get())
                || ui_state.hud_bottom_hovered.get()
                || ui_state.player_gear_open.get()
                || ui_state.center_overflow_open.get()
                || store.active_enhancement_popover.get() != EnhancementPopover::None;
        }
        if !is_modern || !hud_auto_hide_memo.get() {
            return true;
        }
        ui_state.hud_bottom_hovered.get()
            || ui_state.player_gear_open.get()
            || ui_state.center_overflow_open.get()
            || store.active_enhancement_popover.get() != EnhancementPopover::None
    });

    // Compute reactive stage height from the full-width wrapper width and decoded video aspect
    // ratio (capped at 82-85% of viewport height) rather than combining `.aspect_ratio()` +
    // `.max_h()` on the same element, which caused Taffy to shrink the stage width away from the
    // right edge on wide windows.
    let stage_h_memo = computed(move || {
        let avail_w = ui_state.stage_container_w.get().max(320.0);
        let aspect = stage_aspect_memo.get().clamp(4.0 / 3.0, 21.0 / 9.0);
        let vh = ui_state.watch_viewport_h.get().max(480.0);
        let factor = if wide_stage { 0.85 } else { 0.82 };
        let max_h = (vh * factor).max(320.0);
        (avail_w / aspect).clamp(240.0, max_h)
    });

    let base_stage = if !is_fullscreen_stage {
        let responsive_box = view()
            .w_full()
            .flex_shrink_0()
            .h(move || Length::from(px(stage_h_memo.get())));
        if is_modern && edge_to_edge_theater {
            responsive_box
        } else if is_modern {
            responsive_box
                .rounded_xl()
                .border_1()
                .border_color(move || {
                    let glow = store
                        .settings
                        .with(|s| s.player.enhancements.cinema.ambient_glow);
                    if glow {
                        theme().primary.opacity(0.45)
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
        } else {
            responsive_box
                .rounded_xl()
                .border_1()
                .border_color(move || {
                    let glow = store
                        .settings
                        .with(|s| s.player.enhancements.cinema.ambient_glow);
                    if glow {
                        theme().primary.opacity(0.45)
                    } else {
                        theme().border.opacity(0.5)
                    }
                })
        }
    } else {
        view().flex_1().w_full().h_full()
    };

    let stage_view = base_stage
        .overflow_hidden()
        .relative()
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            let h = bounds.size.height.0;
            if w.is_finite()
                && w > 50.0
                && (ui_state.measured_stage_w.get_untracked() - w).abs() > 1.0
            {
                ui_state.measured_stage_w.set(w);
            }
            if h.is_finite()
                && h > 50.0
                && (ui_state.measured_stage_h.get_untracked() - h).abs() > 1.0
            {
                ui_state.measured_stage_h.set(h);
            }
        })
        // Pure black video canvas stage per DESIGN.md & PROTOTYPES.md
        .bg(move || {
            theme()
                .color("video-stage")
                .unwrap_or_else(|| AdaptiveColor::from(black()))
        })
        // Live pure-native Direct2D libmpv surface (absolutely positioned inset-0 so container
        // aspect-ratio sizing is never distorted by child flow layout, and memo-isolated so
        // 200ms ticks & slider drags NEVER remount!).
        .child(view().absolute().inset_0().child(dynamic(move || {
            if show_native_surface.get() {
                return view()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .relative()
                    .child(
                        native(VIDEO_SURFACE_COMPONENT_NAME)
                            .prop("wheelEnabled", move || {
                                JsonValue::Bool(
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.wheel.enabled),
                                )
                            })
                            .w_full()
                            .h_full(),
                    )
                    .child(when(
                        move || store.watch_loading.get(),
                        move || {
                            view()
                                .absolute()
                                .inset_0()
                                .pb(px(116.0))
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .bg(move || {
                                    theme()
                                        .color("video-stage")
                                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                                        .opacity(0.68)
                                })
                                .child(icon_svg(
                                    IconId::Refresh,
                                    palette_fn,
                                    "hud-foreground",
                                    32.0,
                                ))
                                .child(
                                    text(move || store.tr("watch.loading_streams"))
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                        }),
                                )
                        },
                    ))
                    .child(when(
                        move || store.audio_only.get(),
                        move || {
                            view()
                                .absolute()
                                .inset_0()
                                .pb(px(116.0))
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .bg(move || {
                                    theme()
                                        .color("video-stage")
                                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                                        .opacity(0.92)
                                })
                                .child(icon_svg(
                                    IconId::AudioOnly,
                                    palette_fn,
                                    "hud-foreground",
                                    44.0,
                                ))
                                .child(
                                    text("Audio-Only Playback Active")
                                        .text_base()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                        }),
                                )
                        },
                    ))
                    .into_element();
            }

            if store.watch_loading.get() {
                return view()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .pb(px(116.0))
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(icon_svg(
                        IconId::Refresh,
                        palette_fn,
                        "hud-foreground",
                        32.0,
                    ))
                    .child(
                        text(move || store.tr("watch.loading_streams"))
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                            }),
                    )
                    .into_element();
            }

            let engine = engine_memo.get();
            let ext_preset = store.settings.with_untracked(|s| s.player.external_player);

            if matches!(engine, PlayerEngineKind::External) {
                return view()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_6()
                    .pb(px(116.0))
                    .child(icon_svg(
                        IconId::ExternalLink,
                        palette_fn,
                        "hud-foreground",
                        36.0,
                    ))
                    .child(
                        text("External Player Hand-Off Mode")
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                            }),
                    )
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(ui_button(
                                format!("Launch {}", preset_display_name(ext_preset)),
                                ButtonVariant::Primary,
                                ControlSize::Sm,
                                move || store.launch_active_in_external_player(ext_preset),
                            ))
                            .child(ui_hud_chip(
                                "Switch to libmpv",
                                || false,
                                move || store.set_player_engine(PlayerEngineKind::Libmpv),
                            )),
                    )
                    .into_element();
            }

            if !store.is_test_mode() {
                let diag = store.libmpv_init_error.get();
                return view()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_6()
                    .pb(px(116.0))
                    .child(icon_svg(
                        IconId::Package,
                        palette_fn,
                        "hud-foreground",
                        38.0,
                    ))
                    .child(
                        text(move || store.tr("watch.native_missing_title"))
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                            }),
                    )
                    .child(
                        text(move || store.tr("watch.native_missing_hint"))
                            .text_xs()
                            .text_color(move || {
                                theme()
                                    .color("hud-muted")
                                    .unwrap_or_else(|| theme().muted_foreground)
                            }),
                    )
                    .child(diag.map(|reason| {
                        text(reason)
                            .text_xs()
                            .text_color(move || {
                                theme()
                                    .color("hud-muted")
                                    .unwrap_or_else(|| theme().muted_foreground)
                            })
                    }))
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(ui_button(
                                format!("Open in {}", preset_display_name(ext_preset)),
                                ButtonVariant::Primary,
                                ControlSize::Sm,
                                move || store.launch_active_in_external_player(ext_preset),
                            ))
                            .child(ui_hud_chip(
                                "Signed Packs",
                                || false,
                                move || store.open_settings(SettingsCategory::Packs),
                            ))
                            .child(ui_hud_chip(
                                "Rescan libmpv",
                                || false,
                                move || {
                                    store.refresh_packs();
                                    if store.libmpv_available.get_untracked() {
                                        store.retry_active_watch();
                                    }
                                },
                            )),
                    )
                    .into_element();
            }

            let audio_only = store.audio_only.get();
            let status_label = if audio_only {
                "Audio-Only Playback Active"
            } else {
                "libmpv Direct2D Native Video Stage"
            };

            view()
                .flex_1()
                .w_full()
                .h_full()
                .pb(px(116.0))
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    button()
                        .accessibility_label("Play or pause video")
                        .on_press(move || store.toggle_play_pause())
                        .w(px(64.0))
                        .h(px(64.0))
                        .rounded_full()
                        .bg(move || {
                            theme()
                                .color("hud-scrim")
                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                        })
                        .items_center()
                        .justify_center()
                        .child(dynamic(move || {
                            icon_svg(
                                if is_playing_memo.get() {
                                    IconId::Pause
                                } else {
                                    IconId::Play
                                },
                                palette_fn,
                                "hud-foreground",
                                30.0,
                            )
                        })),
                )
                .child(
                    text(status_label)
                        .text_xs()
                        .text_color(move || {
                            theme()
                                .color("hud-muted")
                                .unwrap_or_else(|| theme().muted_foreground)
                        }),
                )
                .into_element()
        })))
        // Fullscreen-only Playability banner overlay at top of stage
        .child(is_fullscreen_stage.then(move || {
            dynamic(move || {
                let hide_ext = store
                    .settings
                    .with(|s| s.distraction.hide_external_platform_links);
                store.watch_video.with(|opt| {
                    opt.as_ref().and_then(|v| {
                        render_playability_banner(store, &v.playability, &v.summary.id, hide_ext)
                            .map(|banner| {
                                view().absolute().top_3().left_3().right_3().child(banner)
                            })
                    })
                })
            })
        }))
        // Transient top-center Mouse-Wheel / Enhancement OSD Pill
        .child(dynamic(move || {
            store.watch_osd_text.get().map(|osd| {
                view()
                    .absolute()
                    .top_4()
                    .left_0()
                    .right_0()
                    .items_center()
                    .pointer_events(PointerEvents::None)
                    .child(
                        view()
                            .h(px(36.0))
                            .px(px(14.0))
                            .rounded_full()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .bg(move || {
                                theme()
                                    .color("hud-scrim")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    .opacity(0.90)
                            })
                            .border_1()
                            .border_color(move || {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                                    .opacity(0.18)
                            })
                            .child(icon_svg(IconId::Speed, palette_fn, "hud-foreground", 18.0))
                            .child(
                                text(osd)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tabular_nums()
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                            ),
                    )
            })
        }))
        // Non-blocking stream error banner with Retry & External Player hand-off
        .child(dynamic(move || {
            store.watch_error.get().map(|err| {
                let ext_preset = store.settings.with_untracked(|s| s.player.external_player);
                view()
                    .absolute()
                    .top_3()
                    .left_3()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.88)
                    })
                    .border_1()
                    .border_color(move || theme().border)
                    .child(
                        text(err)
                            .text_xs()
                            .number_of_lines(1u32)
                            .text_color(move || {
                                theme()
                                    .color("hud-muted")
                                    .unwrap_or_else(|| theme().muted_foreground)
                            }),
                    )
                    .child(ui_hud_chip(
                        move || store.tr("watch.retry_stream"),
                        || false,
                        move || store.retry_active_watch(),
                    ))
                    .child(ui_hud_chip(
                        "External",
                        || false,
                        move || store.launch_active_in_external_player(ext_preset),
                    ))
                    .child(ui_hud_chip(
                        "Dismiss",
                        || false,
                        move || store.watch_error.set(None),
                    ))
            })
        }))
        // Full-fidelity Subtitle Studio fallback overlay rendered ONLY when native `libmpv` does
        // not already have an active subtitle track selected (preventing duplicate subtitles while
        // honoring font family, size, scale, bold, italic, color, opacity, border style, outline,
        // shadow, box backdrop, letter spacing, alignment, position, margins, and sync delay).
        .child(dynamic(move || {
            if !store.captions_enabled.get() {
                return None;
            }
            let native_sub_active = show_native_surface.get()
                && store
                    .native_telemetry
                    .with(|t| t.active_sub_track_id.is_some());
            if native_sub_active {
                return None;
            }
            let (st, scale_pct, delay_ms) = store.settings.with(|s| {
                (
                    s.player.subtitle_style.clone(),
                    s.player.caption_font_scale_percent,
                    s.player.subtitle_delay_ms,
                )
            });
            let pos = store.playback_pos_secs.get() - (f64::from(delay_ms) / 1000.0);
            let cue_text = store.transcript_cues.with(|cues| {
                if cues.is_empty() {
                    return None;
                }
                cues.iter()
                    .rev()
                    .find(|c| {
                        let end = c.start_secs + c.duration_secs.max(0.5);
                        pos >= c.start_secs && pos <= end + 0.6
                    })
                    .or_else(|| cues.iter().rev().find(|c| c.start_secs <= pos))
                    .map(|c| c.text.clone())
                    .filter(|t| !t.trim().is_empty())
            })?;

            let stage_h = ui_state.measured_stage_h.get().max(320.0);
            let margin_x = f32::from(st.margin_x).clamp(0.0, 150.0);
            let margin_y = f32::from(st.margin_y).clamp(0.0, 150.0);
            let usable_h = (stage_h - 88.0 - margin_y).max(120.0);
            let top_px = match st.align_y {
                SubtitleAlignY::Top => {
                    let frac = (f32::from(st.vertical_pos_percent) / 100.0).clamp(0.0, 1.0);
                    (margin_y + 12.0 + frac * (usable_h * 0.35)).min(stage_h - 110.0)
                }
                SubtitleAlignY::Center => (stage_h * 0.45).max(32.0),
                SubtitleAlignY::Bottom => {
                    let frac = (f32::from(st.vertical_pos_percent) / 100.0).clamp(0.0, 1.0);
                    (16.0 + frac * (usable_h - 28.0)).clamp(16.0, (stage_h - 92.0).max(24.0))
                }
            };

            let font_px =
                ((f32::from(st.font_size) * 0.42) * (f32::from(scale_pct) / 100.0)).clamp(11.0, 64.0);
            let fg_alpha = (f32::from(st.text_opacity) / 100.0).clamp(0.15, 1.0);
            let bg_alpha = (f32::from(st.background_opacity) / 100.0).clamp(0.0, 1.0);

            let mut cap_txt = text(cue_text)
                .text_size(px(font_px))
                .text_color(adaptive_color_from_hex(&st.text_color_hex, fg_alpha))
                .font_weight(if st.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                });
            if st.italic {
                cap_txt = cap_txt.italic();
            }
            if let Some(ref fam) = st.font_family {
                let trimmed = fam.trim();
                if !trimmed.is_empty() {
                    cap_txt = cap_txt.font_family(SharedString::from(trimmed.to_owned()));
                }
            }
            if st.letter_spacing.abs() > 0.01 {
                cap_txt =
                    cap_txt.letter_spacing(px((st.letter_spacing * 0.5).clamp(-1.5, 6.0)));
            }
            cap_txt = match st.align_x {
                SubtitleAlignX::Left => cap_txt.text_left(),
                SubtitleAlignX::Center => cap_txt.text_center(),
                SubtitleAlignX::Right => cap_txt.text_right(),
            };
            if st.shadow_offset > 0.1 && st.shadow_opacity > 0 {
                let shadow_col = adaptive_color_from_hex(
                    &st.shadow_color_hex,
                    (f32::from(st.shadow_opacity) / 100.0).clamp(0.0, 1.0),
                );
                cap_txt = if st.shadow_offset >= 3.5 {
                    cap_txt.text_shadow_lg()
                } else if st.shadow_offset >= 1.5 {
                    cap_txt.text_shadow_md()
                } else {
                    cap_txt.text_shadow_sm()
                }
                .text_shadow_color(shadow_col);
            } else if st.border_size > 0.1 && st.border_opacity > 0 {
                cap_txt = cap_txt.text_shadow_sm().text_shadow_color(
                    adaptive_color_from_hex(
                        &st.border_color_hex,
                        (f32::from(st.border_opacity) / 100.0).clamp(0.0, 1.0),
                    ),
                );
            }

            let mut cap_box = view().max_w(relative(0.92)).px_3().py_1();
            match st.border_style {
                SubtitleBorderStyle::OpaqueBox => {
                    cap_box = cap_box
                        .rounded_lg()
                        .bg(adaptive_color_from_hex(&st.background_color_hex, bg_alpha));
                }
                SubtitleBorderStyle::BackgroundBox => {
                    cap_box = cap_box
                        .px_4()
                        .py_2()
                        .rounded_sm()
                        .bg(adaptive_color_from_hex(&st.background_color_hex, bg_alpha));
                    if st.border_size > 0.1 && st.border_opacity > 0 {
                        cap_box = cap_box
                            .border(px((st.border_size * 0.35).clamp(0.5, 2.5)))
                            .border_color(adaptive_color_from_hex(
                                &st.border_color_hex,
                                f32::from(st.border_opacity) / 100.0,
                            ));
                    }
                }
                SubtitleBorderStyle::OutlineAndShadow => {
                    if st.background_opacity > 0 {
                        cap_box = cap_box
                            .rounded_md()
                            .bg(adaptive_color_from_hex(&st.background_color_hex, bg_alpha));
                    }
                }
            }

            let mut container = view()
                .absolute()
                .top(px(top_px))
                .left_0()
                .right_0()
                .px(px(margin_x.max(12.0)))
                .pointer_events(PointerEvents::None);
            container = match st.align_x {
                SubtitleAlignX::Left => container.items_start(),
                SubtitleAlignX::Center => container.items_center(),
                SubtitleAlignX::Right => container.items_end(),
            };
            Some(container.child(cap_box.child(cap_txt)))
        }))
        // Top-right non-overlapping overlay stack: Cinema Dim exit + SponsorBlock AutoSkip Toast + MuteAudio badge
        .child(
            view()
                .absolute()
                .top_3()
                .right_3()
                .items_end()
                .gap_2()
                .child(when(
                    move || {
                        !is_fullscreen_stage
                            && store
                                .settings
                                .with(|s| s.player.enhancements.cinema.enabled)
                    },
                    move || {
                        ui_hud_chip(
                            "Lights On (Esc)",
                            || false,
                            move || store.toggle_cinema_dimming(),
                        )
                    },
                ))
                .child(dynamic(move || {
                    store.skipped_toast.get().map(|toast| {
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(move || {
                                theme()
                                    .color("hud-scrim")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    .opacity(0.92)
                            })
                            .border_1()
                            .border_color(move || theme().primary)
                            .child(icon_svg(IconId::Shield, palette_fn, "hud-foreground", 16.0))
                            .child(
                                text(format!(
                                    "Skipped {} segment",
                                    sponsor_category_label(toast.category)
                                ))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    theme()
                                        .color("hud-foreground")
                                        .unwrap_or_else(|| theme().primary_foreground)
                                }),
                            )
                            .child(ui_button(
                                "Unskip",
                                ButtonVariant::Primary,
                                ControlSize::Xs,
                                move || store.unskip_last_segment(),
                            ))
                            .child(ui_hud_chip(
                                "Dismiss",
                                || false,
                                move || store.skipped_toast.set(None),
                            ))
                    })
                }))
                .child(when(
                    move || store.sponsor_muted_active.get(),
                    move || {
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(move || {
                                theme()
                                    .color("hud-scrim")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    .opacity(0.92)
                            })
                            .border_1()
                            .border_color(move || {
                                theme().color("warning").unwrap_or_else(|| theme().primary)
                            })
                            .child(icon_svg(
                                IconId::VolumeMute,
                                palette_fn,
                                "hud-foreground",
                                15.0,
                            ))
                            .child(
                                text("SponsorBlock Muted Audio")
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                            )
                    },
                )),
        )
        // SponsorBlock PromptToSkip interactive skip chip above HUD
        .child(dynamic(move || {
            store.sponsor_prompt.get().map(|prompt| {
                view()
                    .absolute()
                    .bottom(px(96.0))
                    .right_4()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.94)
                    })
                    .border_1()
                    .border_color(move || theme().primary)
                    .child(icon_svg(IconId::Shield, palette_fn, "hud-foreground", 16.0))
                    .child(
                        text(format!(
                            "Skip {} (to {})",
                            sponsor_category_label(prompt.category),
                            format_duration(prompt.target_secs.max(0.0) as u64)
                        ))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums()
                        .text_color(move || {
                            theme()
                                .color("hud-foreground")
                                .unwrap_or_else(|| theme().primary_foreground)
                        }),
                    )
                    .child(ui_button(
                        "Skip",
                        ButtonVariant::Primary,
                        ControlSize::Xs,
                        move || store.accept_sponsor_prompt(),
                    ))
                    .child(ui_hud_chip(
                        "Dismiss",
                        || false,
                        move || store.dismiss_sponsor_prompt(),
                    ))
            })
        }))
        // Autoplay Next countdown overlay when PlaybackState::Ended triggers queue advance
        .child(dynamic(move || {
            store.autoplay_next_countdown.get().map(|cd| {
                let hide_uploader = store
                    .settings
                    .with_untracked(|s| s.parental.hide_uploader_names);
                view()
                    .absolute()
                    .inset_0()
                    .pb(px(90.0))
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.72)
                    })
                    .child(
                        view()
                            .w(px(360.0))
                            .p_4()
                            .gap_3()
                            .rounded_xl()
                            .bg(move || {
                                theme()
                                    .color("hud-scrim")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    .opacity(0.96)
                            })
                            .border_1()
                            .border_color(move || theme().primary)
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        text("Up Next")
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || {
                                                theme()
                                                    .color("hud-muted")
                                                    .unwrap_or_else(|| theme().muted_foreground)
                                            }),
                                    )
                                    .child(ui_badge(
                                        format!("Playing in {}s", cd.seconds_remaining),
                                        BadgeTone::Primary,
                                    )),
                            )
                            .child(
                                text(cd.next_video.title)
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .number_of_lines(2u32)
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                            )
                            .child((!hide_uploader).then(|| {
                                text(cd.next_video.channel_name)
                                    .text_xs()
                                    .text_color(move || {
                                        theme()
                                            .color("hud-muted")
                                            .unwrap_or_else(|| theme().muted_foreground)
                                    })
                            }))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_end()
                                    .gap_2()
                                    .child(ui_hud_chip(
                                        "Cancel",
                                        || false,
                                        move || store.cancel_autoplay_next(),
                                    ))
                                    .child(ui_button(
                                        "Play Now",
                                        ButtonVariant::Primary,
                                        ControlSize::Sm,
                                        move || store.play_next_in_queue(),
                                    )),
                            ),
                    )
            })
        }))
        // Stats for Nerds HUD overlay (with real libmpv Direct2D telemetry)
        .child(when(
            move || store.stats_for_nerds.get(),
            move || {
                view()
                    .absolute()
                    .top_4()
                    .left_4()
                    .w(px(344.0))
                    .p_3()
                    .gap_1()
                    .rounded_lg()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.92)
                    })
                    .border_1()
                    .border_color(move || theme().border)
                    .child(
                        text("Stats for Nerds")
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                            }),
                    )
                    .child(
                        text(move || {
                            let snap = store.playback.get();
                            let pos_secs = store.playback_pos_secs.get();
                            let dur_secs = store.playback_duration_secs.get().unwrap_or(0.0);
                            let tel = store.native_telemetry.get();
                            let prefix = store.watch_video.with(|v| {
                                v.as_ref()
                                    .map(|d| video_hash_prefix(&d.summary.id))
                                    .unwrap_or_else(|| "----".to_owned())
                            });
                            let transport = store.watch_transport_mode.get();
                            let (loudness, boost, bass, filter_preset) =
                                store.settings.with(|s| {
                                    (
                                        s.player.loudness_normalization,
                                        if s.player.enhancements.audio.boost_enabled {
                                            s.player.enhancements.audio.volume_boost
                                        } else {
                                            1.0
                                        },
                                        s.player.enhancements.audio.bass_boost_db,
                                        s.player.enhancements.filters.preset,
                                    )
                                });
                            let surface = SurfaceMetrics::from_logical_dips(
                                ui_state.measured_stage_w.get_untracked().max(320.0),
                                ui_state.measured_stage_h.get_untracked().max(240.0),
                                pixel_ratio(),
                            );
                            let res_label = match (tel.width, tel.height) {
                                (Some(w), Some(h)) => format!("{w}x{h}"),
                                _ => format!("{}x{}", surface.width_px, surface.height_px),
                            };
                            let vcodec = tel.video_codec.as_deref().unwrap_or("n/a");
                            let acodec = tel.audio_codec.as_deref().unwrap_or("n/a");
                            let hwdec = tel.hwdec_active.as_deref().unwrap_or("auto-copy");
                            let fps_str = tel
                                .fps
                                .map(|f| format!("{f:.1} fps"))
                                .unwrap_or_else(|| "-- fps".to_owned());
                            let cache_str = tel
                                .cache_duration_secs
                                .map(|c| format!("{c:.1}s"))
                                .unwrap_or_else(|| "--".to_owned());
                            SharedString::from(format!(
                                "Engine: {:?} ({transport}) | HW: {hwdec}\nVideo: {res_label} ({vcodec} / {acodec}) | {fps_str} | Drop: {}\nQuality: {} | Rate: {:.2}x | Boost: {:.1}x (+{:.1} dB)\nPosition: {} / {} | Buffer: {cache_str} | Filter: {:?}\nLoudness Norm: {} | DPI: {:.2}x | k-Anon: {}",
                                snap.engine,
                                tel.dropped_frames,
                                quality_label(snap.active_quality),
                                snap.playback_rate,
                                boost,
                                bass,
                                format_duration(pos_secs.max(0.0) as u64),
                                format_duration(dur_secs.max(0.0) as u64),
                                filter_preset,
                                if loudness { "On (-14 LUFS)" } else { "Off" },
                                surface.scale_factor,
                                prefix,
                            ))
                        })
                        .selectable(true)
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || {
                            theme()
                                .color("hud-muted")
                                .unwrap_or_else(|| theme().muted_foreground)
                        }),
                    )
            },
        ))
        // Right-edge floating PiP pop-out icon in Cinema Modern (non-fullscreen)
        .child((is_modern && !is_fullscreen_stage).then(move || {
            view()
                .absolute()
                .right_3()
                .top(relative(0.46))
                .child(
                    button()
                        .accessibility_label("Pop out floating Picture-in-Picture window")
                        .on_press(move || store.pip_window_open.update(|v| *v = !*v))
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded_md()
                        .items_center()
                        .justify_center()
                        .bg(move || {
                            theme()
                                .color("hud-scrim")
                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                                .opacity(0.72)
                        })
                        .border_1()
                        .border_color(move || {
                            theme()
                                .color("hud-foreground")
                                .unwrap_or_else(|| theme().primary_foreground)
                                .opacity(0.18)
                        })
                        .hover(|s| {
                            s.bg(move || {
                                theme()
                                    .color("hud-scrim")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    .opacity(0.92)
                            })
                        })
                        .child(icon_svg(
                            IconId::PictureInPicture,
                            palette_fn,
                            "hud-foreground",
                            18.0,
                        )),
                )
        }))
        // In-Player Settings Gear dark translucent popover in Cinema Modern
        .child(is_modern.then(move || {
            when(
                move || ui_state.player_gear_open.get(),
                move || {
                    view()
                        .absolute()
                        .bottom(px(74.0))
                        .right_4()
                        .on_mouse_enter(move |_: &MouseEvent| ui_state.hud_bottom_hovered.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| {
                            ui_state.hud_bottom_hovered.set(false)
                        })
                        .child(render_in_player_settings_popover(store, ui_state))
                },
            )
        }))
        // Center responsive overflow / narrow-stage enhancement tools popover in Cinema Modern
        .child(is_modern.then(move || {
            when(
                move || ui_state.center_overflow_open.get(),
                move || render_center_overflow_popover(store, ui_state),
            )
        }))
        // In true OS Fullscreen, anchor active HUD popovers cleanly above the bottom HUD bar
        .child(is_fullscreen_stage.then(move || {
            when(
                move || store.active_enhancement_popover.get() != EnhancementPopover::None,
                move || {
                    view()
                        .absolute()
                        .bottom(px(86.0))
                        .right_4()
                        .on_mouse_enter(move |_: &MouseEvent| ui_state.hud_bottom_hovered.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| {
                            ui_state.hud_bottom_hovered.set(false)
                        })
                        .child(render_enhancement_popover(store, ui_state))
                },
            )
        }))
        // Bottom contrast-fixed pure-Rust Player HUD bar with Windows-taskbar-style Auto-Hide
        // hover hot-zone in Cinema Modern (auto-reveals on bottom hover, slides away on leave).
        .child(if is_modern {
            view()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .min_h(px(64.0))
                .justify_end()
                .on_mouse_enter(move |_: &MouseEvent| ui_state.hud_bottom_hovered.set(true))
                .on_mouse_leave(move |_: &MouseEvent| ui_state.hud_bottom_hovered.set(false))
                .child(dynamic(move || {
                    if hud_revealed.get() {
                        render_cinema_modern_hud(store, is_fullscreen_stage, ui_state)
                            .into_element()
                    } else {
                        render_autohide_hairline_bar(store).into_element()
                    }
                }))
                .into_element()
        } else {
            when(
                move || hud_revealed.get(),
                move || render_player_hud(store, is_fullscreen_stage),
            )
            .into_element()
        });

    if is_fullscreen_stage {
        stage_view
    } else {
        view()
            .w_full()
            .flex_shrink_0()
            .on_layout(move |bounds: &Bounds<Points>| {
                let w = bounds.size.width.0;
                if w.is_finite()
                    && w > 50.0
                    && (ui_state.stage_container_w.get_untracked() - w).abs() > 1.0
                {
                    ui_state.stage_container_w.set(w);
                }
            })
            .child(stage_view)
    }
}

fn render_player_hud(store: AppStore, is_fullscreen_stage: bool) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let hud_icon_px = move || (store.current_icon_size_px() * 1.068).clamp(25.0, 36.0);
    let play_icon_px = move || (store.current_icon_size_px() * 1.044).clamp(25.0, 36.0);
    let dur_memo = computed(move || store.playback_duration_secs.get().unwrap_or(740.0).max(1.0));
    let clock_memo = computed(move || {
        (
            store.playback_pos_secs.get().max(0.0) as u64,
            store.playback_duration_secs.get().unwrap_or(0.0).max(0.0) as u64,
        )
    });
    let ab_memo = computed(move || store.playback.with(|p| p.ab_loop));
    let playing_memo = computed(move || {
        store
            .playback
            .with(|p| matches!(p.state, PlaybackState::Playing))
    });
    let muted_memo = computed(move || store.playback.with(|p| matches!(p.mute, MuteMode::Muted)));

    view()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .px_4()
        .py_2()
        .gap_2()
        .bg(move || {
            theme()
                .color("hud-scrim")
                .unwrap_or_else(|| AdaptiveColor::from(black()))
                .opacity(0.90)
        })
        // Unified click-anywhere & drag-to-scrub timeline + Storyboard preview + Heatmap
        .child(render_instant_seekbar(store, dur_memo, ab_memo))
        // Transport controls row (generous scaled `hud-foreground` icons + high-contrast chips)
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                // Left transport cluster
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(
                            button()
                                .accessibility_label("Play or pause")
                                .on_press(move || store.toggle_play_pause())
                                .w(move || Length::from(px((play_icon_px() + 16.0).max(38.0))))
                                .h(move || Length::from(px((play_icon_px() + 16.0).max(38.0))))
                                .rounded_md()
                                .items_center()
                                .justify_center()
                                .hover(|s| {
                                    s.bg(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                            .opacity(0.18)
                                    })
                                })
                                .child(dynamic(move || {
                                    ui_icon(
                                        if playing_memo.get() {
                                            IconId::Pause
                                        } else {
                                            IconId::Play
                                        },
                                        palette_fn,
                                        || ecclesia_tube_core::IconColorMode::Monochrome,
                                        "hud-foreground",
                                        play_icon_px,
                                    )
                                })),
                        )
                        .child(ui_scaled_hud_icon_button(
                            IconId::SkipBack,
                            "Seek backward 10 seconds",
                            hud_icon_px,
                            || false,
                            palette_fn,
                            move || store.seek_by(-10.0),
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::SkipForward,
                            "Seek forward 10 seconds",
                            hud_icon_px,
                            || false,
                            palette_fn,
                            move || store.seek_by(10.0),
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::SkipForward,
                            "Play next video in queue",
                            hud_icon_px,
                            || false,
                            palette_fn,
                            move || store.play_next_in_queue(),
                        ))
                        .child(
                            button()
                                .accessibility_label("Toggle mute")
                                .on_press(move || store.toggle_mute())
                                .w(move || Length::from(px((hud_icon_px() + 14.0).max(34.0))))
                                .h(move || Length::from(px((hud_icon_px() + 14.0).max(34.0))))
                                .rounded_md()
                                .items_center()
                                .justify_center()
                                .hover(|s| {
                                    s.bg(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                            .opacity(0.18)
                                    })
                                })
                                .child(dynamic(move || {
                                    ui_icon(
                                        if muted_memo.get() {
                                            IconId::VolumeMute
                                        } else {
                                            IconId::VolumeHigh
                                        },
                                        palette_fn,
                                        || ecclesia_tube_core::IconColorMode::Monochrome,
                                        "hud-foreground",
                                        hud_icon_px,
                                    )
                                })),
                        )
                        .child(view().w(px(76.0)).child(ui_slider(
                            move || f64::from(store.playback.with(|p| p.volume)),
                            0.0,
                            1.0,
                            0.05,
                            "Volume",
                            move |v| store.set_volume(v as f32),
                        )))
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
                            .ml_2()
                            .text_color(move || {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                            }),
                        )
                        // Inline A-B timestamp chip (clicking opens precision A-B Loop controls)
                        .child(dynamic(move || {
                            ab_memo.get().map(|ab| {
                                let rep_suffix = store
                                    .watch_ab_repeats
                                    .get()
                                    .map(|n| format!(" ({n}x)"))
                                    .unwrap_or_default();
                                button()
                                    .accessibility_label("Open A-B Loop controls")
                                    .on_press(move || {
                                        toggle_popover(store, EnhancementPopover::AbLoopControls);
                                    })
                                    .ml_2()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(move || {
                                        theme().color("info").unwrap_or_else(|| theme().ring)
                                    })
                                    .bg(move || {
                                        theme()
                                            .color("info")
                                            .unwrap_or_else(|| theme().ring)
                                            .opacity(0.20)
                                    })
                                    .child(
                                        text(format!(
                                            "A {} - B {}{}",
                                            format_duration(ab.start.as_secs()),
                                            format_duration(ab.end.as_secs()),
                                            rep_suffix,
                                        ))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .tabular_nums()
                                        .text_color(
                                            move || {
                                                theme()
                                                    .color("hud-foreground")
                                                    .unwrap_or_else(|| theme().primary_foreground)
                                            },
                                        ),
                                    )
                            })
                        })),
                )
                // Right HUD controls: Highlight, Speed, Quality, Audio, CC, A-B, Engine, Audio-Only, Mini, PiP, Theater, Fullscreen, Stats
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(dynamic(move || {
                            store.sponsor_highlight_secs.get().map(|ts| {
                                ui_hud_chip(
                                    format!("Highlight {}", format_duration(ts.max(0.0) as u64)),
                                    || false,
                                    move || store.jump_to_sponsor_highlight(),
                                )
                            })
                        }))
                        .child(ui_hud_chip(
                            move || {
                                SharedString::from(format!(
                                    "{:.2}x",
                                    store.playback.with(|p| p.playback_rate)
                                ))
                            },
                            move || (store.playback.with(|p| p.playback_rate) - 1.0).abs() > 0.01,
                            move || {
                                let cur = store.playback.with_untracked(|p| p.playback_rate);
                                let next = if cur < 0.75 {
                                    0.75
                                } else if cur < 1.0 {
                                    1.0
                                } else if cur < 1.25 {
                                    1.25
                                } else if cur < 1.5 {
                                    1.5
                                } else if cur < 2.0 {
                                    2.0
                                } else {
                                    0.5
                                };
                                store.set_playback_rate(next);
                            },
                        ))
                        .child(ui_hud_chip(
                            move || {
                                SharedString::from(quality_label(
                                    store.playback.with(|p| p.active_quality),
                                ))
                            },
                            move || {
                                store.active_enhancement_popover.get()
                                    == EnhancementPopover::QualityPicker
                            },
                            move || toggle_popover(store, EnhancementPopover::QualityPicker),
                        ))
                        .child(ui_hud_chip(
                            move || {
                                let track = store.active_audio_track_id.get();
                                if track.is_empty() || track == "auto" {
                                    SharedString::from("Audio")
                                } else {
                                    SharedString::from(format!("Audio #{track}"))
                                }
                            },
                            move || {
                                store.active_enhancement_popover.get()
                                    == EnhancementPopover::AudioTrackPicker
                            },
                            move || toggle_popover(store, EnhancementPopover::AudioTrackPicker),
                        ))
                        .child(ui_hud_chip(
                            move || {
                                if !store.captions_enabled.get() {
                                    SharedString::from("CC")
                                } else if let Some(lang) = store.active_caption_lang.get() {
                                    SharedString::from(format!("CC ({lang})"))
                                } else {
                                    SharedString::from("CC On")
                                }
                            },
                            move || {
                                store.captions_enabled.get()
                                    || store.active_enhancement_popover.get()
                                        == EnhancementPopover::SubtitlePicker
                            },
                            move || toggle_popover(store, EnhancementPopover::SubtitlePicker),
                        ))
                        .child(ui_hud_chip(
                            "A-B",
                            move || {
                                store.playback.with(|p| p.ab_loop.is_some())
                                    || store.active_enhancement_popover.get()
                                        == EnhancementPopover::AbLoopControls
                            },
                            move || toggle_popover(store, EnhancementPopover::AbLoopControls),
                        ))
                        .child(ui_hud_chip(
                            move || match store.playback.with(|p| p.engine) {
                                PlayerEngineKind::Libmpv => SharedString::from("libmpv"),
                                PlayerEngineKind::External => SharedString::from("External"),
                            },
                            || false,
                            move || {
                                let next = match store.playback.with_untracked(|p| p.engine) {
                                    PlayerEngineKind::Libmpv => PlayerEngineKind::External,
                                    PlayerEngineKind::External => PlayerEngineKind::Libmpv,
                                };
                                store.set_player_engine(next);
                            },
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::AudioOnly,
                            "Audio-only mode",
                            hud_icon_px,
                            move || store.audio_only.get(),
                            palette_fn,
                            move || store.toggle_audio_only(),
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::MiniPlayer,
                            "Dock to corner mini-player",
                            hud_icon_px,
                            move || store.mini_player_open.get(),
                            palette_fn,
                            move || store.toggle_mini_player(),
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::PictureInPicture,
                            "Floating 16:9 Picture-in-Picture window",
                            hud_icon_px,
                            move || store.pip_window_open.get(),
                            palette_fn,
                            move || store.pip_window_open.update(|v| *v = !*v),
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::Theater,
                            "Toggle theater mode",
                            hud_icon_px,
                            move || matches!(store.viewing_mode.get(), ViewingMode::Theatre),
                            palette_fn,
                            move || {
                                if store.is_fullscreen_untracked() {
                                    store.exit_fullscreen();
                                }
                                store.viewing_mode.update(|m| {
                                    *m = match *m {
                                        ViewingMode::Theatre => ViewingMode::Standard,
                                        _ => ViewingMode::Theatre,
                                    };
                                });
                            },
                        ))
                        .child(is_fullscreen_stage.then(move || {
                            ui_hud_chip(
                                move || store.tr("watch.exit_fullscreen_hint"),
                                || true,
                                move || store.exit_fullscreen(),
                            )
                        }))
                        .child(ui_scaled_hud_icon_button(
                            IconId::Fullscreen,
                            "Toggle fullscreen (F / F11)",
                            hud_icon_px,
                            move || store.is_fullscreen(),
                            palette_fn,
                            move || store.toggle_fullscreen(),
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::Stats,
                            "Toggle Stats for Nerds",
                            hud_icon_px,
                            move || store.stats_for_nerds.get(),
                            palette_fn,
                            move || store.toggle_stats_for_nerds(),
                        )),
                ),
        )
}

/// Unified click-anywhere & drag-to-scrub cinema timeline bar (works identically in Standard,
/// Theater, and Edge-to-Edge OS Fullscreen HUDs). Includes a Most-Replayed heatmap curve overlay
/// and hover timestamp tooltip with Storyboard sprite-sheet frame cropping.
fn render_instant_seekbar(
    store: AppStore,
    dur_memo: Memo<f64>,
    ab_memo: Memo<Option<ecclesia_tube_core::AbLoopRange>>,
) -> impl IntoElement {
    let track_width = stored(0.0_f64);
    let drag_origin_x = stored(0.0_f64);
    let hover_x = signal(None::<f64>);

    let secs_at_x = move |x: f64| -> Option<f64> {
        let w = track_width.get();
        if !w.is_finite() || w <= 1.0 {
            return None;
        }
        let rtl = is_rtl(store.locale.get_untracked());
        let raw_frac = if rtl { 1.0 - (x / w) } else { x / w };
        let dur = store
            .playback_duration_secs
            .get_untracked()
            .unwrap_or(740.0)
            .max(1.0);
        Some(raw_frac.clamp(0.0, 1.0) * dur)
    };

    view()
        .w_full()
        .h(px(22.0))
        .relative()
        .justify_center()
        .cursor(Cursor::Pointer)
        .accessible(true)
        .role(AccessibilityRole::Adjustable)
        .label("Playback timeline")
        .accessibility_actions(vec![
            AccessibilityActionDef {
                name: "increment".into(),
                label: None,
            },
            AccessibilityActionDef {
                name: "decrement".into(),
                label: None,
            },
        ])
        .on_accessibility_action(move |action: &str| match action {
            "increment" => store.seek_by(5.0),
            "decrement" => store.seek_by(-5.0),
            _ => {}
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            track_width.replace(f64::from(bounds.size.width.0));
        })
        .on_mouse_enter(move |e: &MouseEvent| {
            hover_x.set(Some(f64::from(e.position.x.0)));
        })
        .on_mouse_move(move |e: &MouseEvent| {
            hover_x.set(Some(f64::from(e.position.x.0)));
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            hover_x.set(None);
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
            hover_x.set(Some(x));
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
        // Most-Replayed Heatmap curve overlay layered subtly above the progress rail
        .child(dynamic(move || {
            let buckets = store.watch_heatmap.get();
            if buckets.is_empty() {
                return None;
            }
            let bars = downsample_heatmap(&buckets, 72);
            let mut strip = view()
                .absolute()
                .bottom(px(14.0))
                .left_0()
                .right_0()
                .h(px(16.0))
                .flex_row()
                .items_end()
                .gap(px(1.0))
                .pointer_events(PointerEvents::None);
            for norm in bars {
                let is_peak = norm >= 0.78;
                strip = strip.child(
                    view()
                        .flex_1()
                        .h(relative(norm.clamp(0.08, 1.0)))
                        .rounded_t(px(1.5))
                        .bg(move || {
                            if is_peak {
                                theme().primary.opacity(0.65)
                            } else {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                                    .opacity(0.30)
                            }
                        }),
                );
            }
            Some(strip)
        }))
        // Storyboard sprite-frame preview + hover timestamp & chapter tooltip
        .child(dynamic(move || {
            let raw_x = hover_x.get()?;
            let w = track_width.get();
            if !w.is_finite() || w <= 1.0 {
                return None;
            }
            let clamped_x = raw_x.clamp(0.0, w);
            let rtl = is_rtl(store.locale.get_untracked());
            let frac = if rtl {
                1.0 - (clamped_x / w)
            } else {
                clamped_x / w
            }
            .clamp(0.0, 1.0);
            let dur = dur_memo.get();
            let hover_secs = frac * dur;
            let hover_u64 = hover_secs.max(0.0) as u64;

            let frame_pair = store.storyboard_frame_at(hover_secs).and_then(|frame| {
                let spec = store
                    .watch_storyboard
                    .with(|opt| opt.as_ref().map(|calc| calc.spec().clone()))?;
                Some((frame, spec))
            });
            let hovered_chapter = store.watch_video.with(|opt| {
                opt.as_ref().and_then(|d| {
                    enrich_active_chapter_index(&d.chapters, hover_u64)
                        .and_then(|idx| d.chapters.get(idx).map(|c| c.title.clone()))
                })
            });
            let hovered_segment = store.sponsor_segments.with(|segs| {
                segs.iter()
                    .find(|seg| {
                        if seg.category == SponsorCategory::PoiHighlight {
                            (hover_secs - seg.start_secs).abs() <= 2.0
                        } else {
                            hover_secs >= seg.start_secs && hover_secs <= seg.end_secs
                        }
                    })
                    .map(|seg| seg.category)
            });

            let tip_w: f32 = if frame_pair.is_some() {
                172.0
            } else if hovered_segment.is_some() {
                156.0
            } else {
                110.0
            };
            let tip_left =
                ((clamped_x as f32) - tip_w * 0.5).clamp(0.0, (w as f32 - tip_w).max(0.0));

            let mut card = view()
                .absolute()
                .bottom(px(28.0))
                .left(px(tip_left))
                .w(px(tip_w))
                .p(px(6.0))
                .gap_1()
                .items_center()
                .rounded_md()
                .pointer_events(PointerEvents::None)
                .bg(move || {
                    theme()
                        .color("hud-scrim")
                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                        .opacity(0.94)
                })
                .border_1()
                .border_color(move || {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().primary_foreground)
                        .opacity(0.22)
                });

            if let Some((frame, spec)) = frame_pair {
                let preview_w: f32 = 160.0;
                let preview_h: f32 = if frame.width > 0 && frame.height > 0 {
                    (preview_w * (frame.height as f32 / frame.width as f32)).clamp(64.0, 108.0)
                } else {
                    90.0
                };
                let scale_x = preview_w / frame.width.max(1) as f32;
                let scale_y = preview_h / frame.height.max(1) as f32;
                let sheet_w = (spec.cols.max(1) * spec.frame_width.max(1)) as f32 * scale_x;
                let sheet_h = (spec.rows.max(1) * spec.frame_height.max(1)) as f32 * scale_y;
                let offset_x = -(frame.src_x as f32 * scale_x);
                let offset_y = -(frame.src_y as f32 * scale_y);

                card = card.child(
                    view()
                        .w(px(preview_w))
                        .h(px(preview_h))
                        .rounded_sm()
                        .overflow_hidden()
                        .relative()
                        .bg(move || {
                            theme()
                                .color("video-stage")
                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                        })
                        .child(
                            image(frame.sheet_url)
                                .absolute()
                                .left(px(offset_x))
                                .top(px(offset_y))
                                .w(px(sheet_w))
                                .h(px(sheet_h))
                                .object_fit(ResizeMode::Stretch),
                        ),
                );
            }

            card = card.child(
                text(format_duration(hover_u64))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .tabular_nums()
                    .text_color(move || {
                        theme()
                            .color("hud-foreground")
                            .unwrap_or_else(|| theme().primary_foreground)
                    }),
            );

            if let Some(ch_title) = hovered_chapter {
                card = card.child(
                    text(ch_title)
                        .w_full()
                        .truncate()
                        .number_of_lines(1u32)
                        .text_xs()
                        .text_color(move || {
                            theme()
                                .color("hud-muted")
                                .unwrap_or_else(|| theme().muted_foreground)
                        }),
                );
            }

            if let Some(seg_cat) = hovered_segment {
                card = card.child(ui_badge(
                    format!("Segment: {}", sponsor_category_label(seg_cat)),
                    if seg_cat == SponsorCategory::PoiHighlight {
                        BadgeTone::Success
                    } else {
                        BadgeTone::Warning
                    },
                ));
            }

            Some(card)
        }))
        // Visual 6 px rail: buffered horizon, watched fill, SponsorBlock segments, A-B loop pins
        .child(
            view()
                .w_full()
                .h(px(6.0))
                .rounded_full()
                .overflow_hidden()
                .relative()
                .pointer_events(PointerEvents::None)
                .bg(move || {
                    theme()
                        .color("progress-track")
                        .unwrap_or_else(|| theme().muted)
                })
                // Buffered horizon
                .child(
                    view()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .style_with(move |s| {
                            let buf = store.playback_buffered_secs.get();
                            let dur = dur_memo.get();
                            let pct = (buf / dur).clamp(0.0, 1.0) as f32;
                            s.w(relative(pct)).bg(move || {
                                theme()
                                    .color("progress-buffered")
                                    .unwrap_or_else(|| theme().muted_foreground)
                            })
                        }),
                )
                // Watched progress fill
                .child(
                    view()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .style_with(move |s| {
                            let pos = store.playback_pos_secs.get();
                            let dur = dur_memo.get();
                            let pct = (pos / dur).clamp(0.0, 1.0) as f32;
                            s.w(relative(pct)).bg(move || {
                                theme()
                                    .color("progress-watched")
                                    .unwrap_or_else(|| theme().primary)
                            })
                        }),
                )
                // SponsorBlock colored segments + Highlight POI marker
                .child(dynamic(move || {
                    let dur = dur_memo.get();
                    let mut row = view().absolute().inset_0();
                    for seg in store.sponsor_segments.get() {
                        let left_pct = (seg.start_secs / dur).clamp(0.0, 1.0) as f32;
                        let token_name = sponsor_token_key(seg.category);
                        if seg.category == SponsorCategory::PoiHighlight {
                            row = row.child(
                                view()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(left_pct))
                                    .w(px(3.0))
                                    .bg(move || {
                                        theme().color(token_name).unwrap_or_else(|| theme().primary)
                                    }),
                            );
                        } else {
                            let width_pct =
                                ((seg.end_secs - seg.start_secs) / dur).clamp(0.01, 1.0) as f32;
                            row = row.child(
                                view()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(left_pct))
                                    .w(relative(width_pct))
                                    .bg(move || {
                                        theme().color(token_name).unwrap_or_else(|| theme().primary)
                                    }),
                            );
                        }
                    }
                    row
                }))
                // Segmented chapter divider notches along the 6 px scrub rail
                .child(dynamic(move || {
                    let dur = dur_memo.get();
                    let chapters = store
                        .watch_video
                        .with(|opt| opt.as_ref().map(|d| d.chapters.clone()).unwrap_or_default());
                    if chapters.len() <= 1 {
                        return None;
                    }
                    let mut marks = view().absolute().inset_0();
                    for ch in chapters {
                        if ch.start_secs == 0 {
                            continue;
                        }
                        let pct = (ch.start_secs as f64 / dur).clamp(0.0, 1.0) as f32;
                        if (0.01..=0.99).contains(&pct) {
                            marks = marks.child(
                                view()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(pct))
                                    .w(px(2.0))
                                    .bg(move || {
                                        theme()
                                            .color("video-stage")
                                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    }),
                            );
                        }
                    }
                    Some(marks)
                }))
                // A-B Loop range highlight + 2 px solid bracket pins
                .child(dynamic(move || {
                    let dur = dur_memo.get();
                    ab_memo.get().map(|ab| {
                        let a_pct = (ab.start.as_secs_f64() / dur).clamp(0.0, 1.0) as f32;
                        let b_pct = (ab.end.as_secs_f64() / dur).clamp(0.0, 1.0) as f32;
                        let span = (b_pct - a_pct).max(0.01);
                        view()
                            .absolute()
                            .inset_0()
                            .child(
                                view()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(a_pct))
                                    .w(relative(span))
                                    .bg(move || {
                                        theme()
                                            .color("info")
                                            .unwrap_or_else(|| theme().ring)
                                            .opacity(0.35)
                                    }),
                            )
                            .child(
                                view()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(a_pct))
                                    .w(px(2.0))
                                    .bg(move || {
                                        theme().color("info").unwrap_or_else(|| theme().ring)
                                    }),
                            )
                            .child(
                                view()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(b_pct))
                                    .w(px(2.0))
                                    .bg(move || {
                                        theme().color("info").unwrap_or_else(|| theme().ring)
                                    }),
                            )
                    })
                })),
        )
        // High-contrast 14 px circular playhead thumb riding directly on the timeline
        .child(
            view()
                .absolute()
                .top(relative(0.5))
                .translate_x(relative(-0.5))
                .translate_y(relative(-0.5))
                .w(px(14.0))
                .h(px(14.0))
                .rounded_full()
                .pointer_events(PointerEvents::None)
                .bg(move || theme().primary)
                .border_2()
                .border_color(move || {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().background)
                })
                .style_with(move |s| {
                    let pos = store.playback_pos_secs.get();
                    let dur = dur_memo.get();
                    let pct = (pos / dur).clamp(0.0, 1.0) as f32;
                    s.left(relative(pct))
                }),
        )
}

/// Renders the compact single-row icon-only Player Enhancement Action Bar directly beneath
/// the video stage. Every button shows a crisp `18 px` pure-vector icon with dynamic hover
/// tooltip text (`ui_icon_tooltip_button`) and zero inline text labels.
fn render_enhancement_bar(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let ext_preset = move || store.settings.with(|s| s.player.external_player);
    let divider = || {
        view()
            .w(px(1.0))
            .h(px(20.0))
            .mx_1()
            .bg(move || theme().border)
    };

    view()
        .w_full()
        .min_h(px(40.0))
        .px_2()
        .py_1()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        // Left cluster: Audio/Visual & Playback Enhancements (pure icon-only with hover tooltips)
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(ui_icon_tooltip_button(
                    IconId::VolumeBoost,
                    move || {
                        let (on, gain) = store.settings.with(|s| {
                            (
                                s.player.enhancements.audio.boost_enabled,
                                s.player.enhancements.audio.volume_boost,
                            )
                        });
                        if on && gain > 1.01 {
                            SharedString::from(format!("Audio Booster ({gain:.1}x)"))
                        } else {
                            SharedString::from("Audio Booster (1.0x)")
                        }
                    },
                    move || {
                        store.active_enhancement_popover.get() == EnhancementPopover::AudioBoost
                            || store.settings.with(|s| {
                                s.player.enhancements.audio.boost_enabled
                                    && s.player.enhancements.audio.volume_boost > 1.01
                            })
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || toggle_popover(store, EnhancementPopover::AudioBoost),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::VideoFilters,
                    move || {
                        let (on, preset) = store.settings.with(|s| {
                            (
                                s.player.enhancements.filters.enabled,
                                s.player.enhancements.filters.preset,
                            )
                        });
                        if on && preset != VideoFilterPreset::Normal {
                            SharedString::from(format!(
                                "Video Filters ({})",
                                filter_short_name(preset)
                            ))
                        } else {
                            SharedString::from("Video Filters")
                        }
                    },
                    move || {
                        store.active_enhancement_popover.get() == EnhancementPopover::VideoFilters
                            || store
                                .settings
                                .with(|s| s.player.enhancements.filters.enabled)
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || toggle_popover(store, EnhancementPopover::VideoFilters),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::CinemaDim,
                    move || {
                        let (on, opacity) = store.settings.with(|s| {
                            (
                                s.player.enhancements.cinema.enabled,
                                s.player.enhancements.cinema.backdrop_opacity,
                            )
                        });
                        if on {
                            SharedString::from(format!("Cinema Dimming ({:.0}%)", opacity * 100.0))
                        } else {
                            SharedString::from("Cinema Dimming")
                        }
                    },
                    move || {
                        store
                            .settings
                            .with(|s| s.player.enhancements.cinema.enabled)
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || store.toggle_cinema_dimming(),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::Speed,
                    move || {
                        SharedString::from(format!(
                            "Playback Speed ({:.2}x)",
                            store.playback.with(|p| p.playback_rate)
                        ))
                    },
                    move || {
                        store.active_enhancement_popover.get() == EnhancementPopover::SpeedControl
                            || (store.playback.with(|p| p.playback_rate) - 1.0).abs() > 0.01
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || toggle_popover(store, EnhancementPopover::SpeedControl),
                ))
                .child(divider())
                .child(ui_icon_tooltip_button(
                    IconId::RepeatOne,
                    move || {
                        if store.watch_looping.get() {
                            SharedString::from("Loop Video (On)")
                        } else {
                            SharedString::from("Loop Video")
                        }
                    },
                    move || store.watch_looping.get(),
                    palette_fn,
                    icon_mode_fn,
                    move || store.toggle_loop_video(),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::Loop,
                    move || match (
                        store.playback.with(|p| p.ab_loop),
                        store.watch_ab_repeats.get(),
                    ) {
                        (Some(_), Some(n)) => SharedString::from(format!("A-B Loop ({n}x)")),
                        (Some(_), None) => SharedString::from("A-B Loop (Active)"),
                        _ => SharedString::from("A-B Loop"),
                    },
                    move || {
                        store.playback.with(|p| p.ab_loop.is_some())
                            || store.active_enhancement_popover.get()
                                == EnhancementPopover::AbLoopControls
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || toggle_popover(store, EnhancementPopover::AbLoopControls),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::Shield,
                    move || {
                        let count = store.sponsor_segments.with(Vec::len);
                        if count > 0 {
                            SharedString::from(format!("SponsorBlock ({count} segments)"))
                        } else {
                            SharedString::from("SponsorBlock")
                        }
                    },
                    move || {
                        store.active_enhancement_popover.get() == EnhancementPopover::SponsorSubmit
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || toggle_popover(store, EnhancementPopover::SponsorSubmit),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::FlipHorizontal,
                    move || {
                        if store
                            .settings
                            .with(|s| s.player.enhancements.transform.flip_horizontal)
                        {
                            SharedString::from("Flip Horizontal (On)")
                        } else {
                            SharedString::from("Flip Horizontal")
                        }
                    },
                    move || {
                        store
                            .settings
                            .with(|s| s.player.enhancements.transform.flip_horizontal)
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || store.flip_video_horizontal(),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::RotateCw,
                    move || {
                        let deg = store
                            .settings
                            .with(|s| s.player.enhancements.transform.rotation.degrees());
                        if deg == 0 {
                            SharedString::from("Rotate 90 deg")
                        } else {
                            SharedString::from(format!("Rotate 90 deg ({deg} deg)"))
                        }
                    },
                    move || {
                        store.settings.with(|s| {
                            s.player.enhancements.transform.rotation != VideoRotation::Deg0
                        })
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || store.rotate_video_90(),
                ))
                .child(when(
                    move || {
                        store.settings.with(|s| {
                            s.player.enhancements.transform.flip_horizontal
                                || s.player.enhancements.transform.rotation != VideoRotation::Deg0
                        })
                    },
                    move || {
                        ui_icon_tooltip_button(
                            IconId::Undo,
                            "Reset Video Transform",
                            || false,
                            palette_fn,
                            icon_mode_fn,
                            move || store.reset_video_transform(),
                        )
                    },
                )),
        )
        // Right cluster: Fullscreen, Screenshot, Sticky Mini, Pop-up PiP, External Player
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(ui_icon_tooltip_button(
                    IconId::Fullscreen,
                    move || {
                        if store.is_fullscreen() {
                            SharedString::from("Exit Fullscreen (F)")
                        } else {
                            SharedString::from("Fullscreen (F)")
                        }
                    },
                    move || store.is_fullscreen(),
                    palette_fn,
                    icon_mode_fn,
                    move || store.toggle_fullscreen(),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::Screenshot,
                    "Capture Screenshot",
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.capture_screenshot(),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::MiniPlayer,
                    "Sticky Mini-Player",
                    move || {
                        store
                            .settings
                            .with(|s| s.player.enhancements.scroll_mini_player.enabled)
                    },
                    palette_fn,
                    icon_mode_fn,
                    move || store.toggle_sticky_mini_player(),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::PictureInPicture,
                    "Pop-up Picture-in-Picture",
                    move || store.pip_window_open.get(),
                    palette_fn,
                    icon_mode_fn,
                    move || store.pip_window_open.update(|v| *v = !*v),
                ))
                .child(ui_icon_tooltip_button(
                    IconId::ExternalLink,
                    move || {
                        SharedString::from(format!(
                            "Open in External Player ({})",
                            preset_display_name(ext_preset())
                        ))
                    },
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.launch_active_in_external_player(ext_preset()),
                )),
        )
}

/// Renders the active anchored Watch popover covering all 10 Watch HUD & Enhancement controls.
fn render_enhancement_popover(store: AppStore, ui_state: WatchUiState) -> impl IntoElement {
    dynamic(move || match store.active_enhancement_popover.get() {
        EnhancementPopover::None => None,
        EnhancementPopover::AudioBoost => Some(render_audio_boost_popover(store).into_element()),
        EnhancementPopover::VideoFilters => {
            Some(render_video_filters_popover(store).into_element())
        }
        EnhancementPopover::SpeedControl => {
            Some(render_speed_control_popover(store).into_element())
        }
        EnhancementPopover::QualityPicker => {
            Some(render_quality_picker_popover(store).into_element())
        }
        EnhancementPopover::AudioTrackPicker => {
            Some(render_audio_track_picker_popover(store).into_element())
        }
        EnhancementPopover::SubtitlePicker => {
            Some(render_subtitle_picker_popover(store, ui_state).into_element())
        }
        EnhancementPopover::AbLoopControls => Some(render_ab_loop_popover(store).into_element()),
        EnhancementPopover::ShareAndQr => Some(render_share_qr_popover(store).into_element()),
        EnhancementPopover::SponsorSubmit => {
            Some(render_sponsor_submit_popover(store).into_element())
        }
        EnhancementPopover::ChannelOverrides => {
            Some(render_channel_overrides_popover(store).into_element())
        }
    })
}

fn render_speed_control_popover(store: AppStore) -> View {
    let presets: [(f32, &'static str); 6] = [
        (0.5, "0.5x"),
        (0.75, "0.75x"),
        (1.0, "1.0x"),
        (1.25, "1.25x"),
        (1.5, "1.5x"),
        (2.0, "2.0x"),
    ];

    view()
        .w(px(340.0))
        .p(px(14.0))
        .gap_3()
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .child(popover_header(store, "Playback Speed"))
        // Fine 0.05x stepper row + click-to-reset readout
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(ui_button(
                    "- 0.05x",
                    ButtonVariant::Secondary,
                    ControlSize::Sm,
                    move || store.adjust_speed_fine(-1),
                ))
                .child(
                    button()
                        .accessibility_label("Reset playback speed to 1.00x")
                        .on_press(move || store.set_playback_rate(1.0))
                        .px_3()
                        .py_1()
                        .rounded(move || theme().radius)
                        .hover(|s| s.bg(move || theme().accent))
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "{:.2}x",
                                    store.playback.with(|p| p.playback_rate)
                                ))
                            })
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(move || theme().popover_foreground),
                        ),
                )
                .child(ui_button(
                    "+ 0.05x",
                    ButtonVariant::Secondary,
                    ControlSize::Sm,
                    move || store.adjust_speed_fine(1),
                )),
        )
        // Continuous 0.07x..16.0x slider
        .child(filter_slider_row(
            "Custom Speed (0.07x - 16.0x)",
            move || SharedString::from(format!("{:.2}x", store.playback.with(|p| p.playback_rate))),
            move || f64::from(store.playback.with(|p| p.playback_rate)),
            0.07,
            16.0,
            0.05,
            move |v| store.set_playback_rate((v as f32).clamp(0.07, 16.0)),
        ))
        // Quick preset pills
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .children(presets.into_iter().map(move |(rate, lbl)| {
                    ui_pill_toggle(
                        lbl,
                        move || {
                            let cur = store.playback.with(|p| p.playback_rate);
                            if (cur - rate).abs() < 0.02 {
                                PillState::Selected
                            } else {
                                PillState::Inactive
                            }
                        },
                        move || store.set_playback_rate(rate),
                    )
                })),
        )
        .child(ui_separator())
        .child(ui_switch(
            move || store.settings.with(|s| s.player.preserve_audio_pitch),
            "Preserve vocal pitch when sped up",
            move |on| store.update_settings(|s| s.player.preserve_audio_pitch = on),
        ))
}

fn popover_header(store: AppStore, title: &'static str) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            text(title)
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .number_of_lines(1u32)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().popover_foreground),
        )
        .child(view().flex_shrink_0().child(ui_button(
            "Close",
            ButtonVariant::Ghost,
            ControlSize::Xs,
            move || {
                store
                    .active_enhancement_popover
                    .set(EnhancementPopover::None)
            },
        )))
}

fn render_quality_picker_popover(store: AppStore) -> View {
    let qualities: [(MediaQuality, &'static str, u32); 9] = [
        (MediaQuality::Auto, "Auto", 0),
        (MediaQuality::P2160, "4K", 2160),
        (MediaQuality::P1440, "1440p", 1440),
        (MediaQuality::P1080, "1080p", 1080),
        (MediaQuality::P720, "720p", 720),
        (MediaQuality::P480, "480p", 480),
        (MediaQuality::P360, "360p", 360),
        (MediaQuality::P240, "240p", 240),
        (MediaQuality::P144, "144p", 144),
    ];
    let manifest = store.watch_manifest.get();
    let available_streams = manifest
        .as_ref()
        .map(|m| m.video_streams.clone())
        .unwrap_or_default();

    let mut pills = view().flex_row().flex_wrap().gap_1();
    for (q, base_label, height) in qualities {
        let label = if height == 0 {
            base_label.to_owned()
        } else {
            let best = available_streams
                .iter()
                .filter(|s| s.height == height)
                .max_by_key(|s| s.fps);
            match best {
                Some(s) if s.is_hdr && s.fps >= 50 => {
                    format!("{base_label} {}fps HDR", s.fps)
                }
                Some(s) if s.fps >= 50 => format!("{base_label} {}fps", s.fps),
                Some(s) if s.is_hdr => format!("{base_label} HDR"),
                _ => base_label.to_owned(),
            }
        };
        pills = pills.child(ui_pill_toggle(
            label,
            move || {
                if store.playback.with(|p| p.active_quality == q) {
                    PillState::Selected
                } else {
                    PillState::Inactive
                }
            },
            move || store.set_quality(q),
        ));
    }

    view()
        .w(px(360.0))
        .p(px(14.0))
        .gap_3()
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .child(popover_header(store, "Video Quality & Stream"))
        .child(pills)
        .child(
            text(move || {
                let tel = store.native_telemetry.get();
                let res = match (tel.width, tel.height) {
                    (Some(w), Some(h)) => format!("{w}x{h}"),
                    _ => "Auto".to_owned(),
                };
                let codec = tel.video_codec.as_deref().unwrap_or("n/a");
                SharedString::from(format!("Active output: {res} ({codec})"))
            })
            .text_xs()
            .tabular_nums()
            .text_color(move || theme().muted_foreground),
        )
        .child(ui_separator())
        .child(
            view().flex_row().flex_wrap().gap_1().children(
                [
                    ("Adaptive DASH", StreamFormatMode::AdaptiveDash),
                    ("Progressive", StreamFormatMode::Progressive),
                    ("HLS", StreamFormatMode::Hls),
                ]
                .into_iter()
                .map(move |(lbl, mode)| {
                    ui_pill_toggle(
                        lbl,
                        move || {
                            if store.settings.with(|s| s.player.format_mode == mode) {
                                PillState::Selected
                            } else {
                                PillState::Inactive
                            }
                        },
                        move || {
                            store.update_settings(|s| s.player.format_mode = mode);
                            let q = store.playback.with_untracked(|p| p.active_quality);
                            store.set_quality(q);
                        },
                    )
                }),
            ),
        )
        .child(ui_switch(
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.disable_high_framerate)
            },
            "Prefer <= 30 fps (lower GPU/battery)",
            move |on| {
                store.update_settings(|s| s.player.enhancements.disable_high_framerate = on);
            },
        ))
}

fn render_audio_track_picker_popover(store: AppStore) -> View {
    let manifest = store.watch_manifest.get();
    let audio_streams = manifest
        .as_ref()
        .map(|m| m.audio_streams.clone())
        .unwrap_or_default();

    // Deduplicate audio streams by (language, track_name) while preserving highest-bitrate entry.
    let mut tracks: Vec<(String, String, bool)> = Vec::new();
    let mut seen_labels: HashSet<String> = HashSet::new();
    for (idx, stream) in audio_streams.iter().enumerate() {
        let lang = stream.language.as_deref().unwrap_or("default");
        let base_name = stream
            .track_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(lang);
        let dedup_key = format!(
            "{}|{}",
            lang.to_ascii_lowercase(),
            base_name.to_ascii_lowercase()
        );
        if !seen_labels.insert(dedup_key) {
            continue;
        }
        let is_original = base_name.to_ascii_lowercase().contains("original")
            || (tracks.is_empty() && !base_name.to_ascii_lowercase().contains("dub"));
        let kbps = stream.bitrate_bps / 1_000;
        let label = if kbps > 0 {
            format!("{base_name} ({lang}, {kbps} kbps)")
        } else {
            format!("{base_name} ({lang})")
        };
        let track_id = (idx + 1).to_string();
        tracks.push((track_id, label, is_original));
    }

    let mut track_list = view().gap_1().child(
        button()
            .on_press(move || store.select_audio_track("auto".to_owned()))
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(move || {
                if store
                    .active_audio_track_id
                    .with(|t| t.is_empty() || t == "auto")
                {
                    theme().primary
                } else {
                    theme().border
                }
            })
            .bg(move || {
                if store
                    .active_audio_track_id
                    .with(|t| t.is_empty() || t == "auto")
                {
                    theme().accent
                } else {
                    theme().background
                }
            })
            .child(
                text("Auto (Default Audio)")
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || theme().foreground),
            )
            .child(ui_badge("Auto", BadgeTone::Neutral)),
    );

    for (tid, label, is_original) in tracks {
        let tid_check = tid.clone();
        let tid_bg = tid.clone();
        let tid_press = tid;
        track_list = track_list.child(
            button()
                .on_press(move || store.select_audio_track(tid_press.clone()))
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .w_full()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(move || {
                    if store.active_audio_track_id.with(|t| t == &tid_check) {
                        theme().primary
                    } else {
                        theme().border
                    }
                })
                .bg(move || {
                    if store.active_audio_track_id.with(|t| t == &tid_bg) {
                        theme().accent
                    } else {
                        theme().background
                    }
                })
                .child(
                    text(label)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .number_of_lines(1u32)
                        .text_xs()
                        .text_color(move || theme().foreground),
                )
                .child(is_original.then(|| ui_badge("Original", BadgeTone::Success))),
        );
    }

    let devices = store.audio_output_devices.get();
    let mut device_pills = view().flex_row().flex_wrap().gap_1();
    if devices.is_empty() {
        device_pills = device_pills.child(ui_pill_toggle(
            "System Default",
            move || {
                if store
                    .settings
                    .with(|s| s.player.audio_output_device.is_none())
                {
                    PillState::Selected
                } else {
                    PillState::Inactive
                }
            },
            move || store.set_audio_output_device(None),
        ));
    } else {
        for (dev_id, dev_label) in devices.into_iter().take(8) {
            let is_auto = dev_id == "auto";
            let dev_stored = stored(dev_id.clone());
            let dev_set = dev_id;
            device_pills = device_pills.child(ui_pill_toggle(
                dev_label,
                move || {
                    let cur = store
                        .settings
                        .with(|s| s.player.audio_output_device.clone());
                    let matched = if is_auto {
                        cur.is_none()
                    } else {
                        dev_stored.with(|d| cur.as_deref() == Some(d.as_str()))
                    };
                    if matched {
                        PillState::Selected
                    } else {
                        PillState::Inactive
                    }
                },
                move || {
                    if is_auto {
                        store.set_audio_output_device(None);
                    } else {
                        store.set_audio_output_device(Some(dev_set.clone()));
                    }
                },
            ));
        }
    }

    view()
        .w(px(380.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .child(popover_header(store, "Audio Tracks & Output Device")),
        )
        .child(ui_separator())
        .child(
            scroll().w_full().max_h(px(420.0)).child(
                view()
                    .w_full()
                    .pl(px(14.0))
                    .pr(px(18.0))
                    .pt(px(10.0))
                    .pb(px(14.0))
                    .gap_3()
                    .child(track_list)
                    .child(ui_separator())
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                text("Output Device")
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().muted_foreground),
                            )
                            .child(ui_button(
                                "Refresh",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || store.refresh_audio_output_devices(),
                            )),
                    )
                    .child(device_pills)
                    .child(ui_separator())
                    .child(ui_switch(
                        move || {
                            store
                                .settings
                                .with(|s| s.player.prefer_original_audio_track)
                        },
                        "Prefer creator original audio language",
                        move |on| {
                            store.update_settings(|s| s.player.prefer_original_audio_track = on)
                        },
                    ))
                    .child(ui_switch(
                        move || store.settings.with(|s| s.player.skip_silence),
                        "Skip silence dynamically",
                        move |on| store.update_settings(|s| s.player.skip_silence = on),
                    )),
            ),
        )
}

fn render_subtitle_live_preview(store: AppStore) -> View {
    view()
        .w_full()
        .h(px(120.0))
        .rounded_lg()
        .overflow_hidden()
        .relative()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || {
            theme()
                .color("video-stage")
                .unwrap_or_else(|| AdaptiveColor::from(black()))
        })
        // Top live telemetry strip inside the dark preview stage
        .child(
            view()
                .absolute()
                .top_2()
                .left_2()
                .right_2()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_1()
                .pointer_events(PointerEvents::None)
                .child(
                    text(move || {
                        store.settings.with(|cfg| {
                            let st = &cfg.player.subtitle_style;
                            let fam = st
                                .font_family
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("System Sans");
                            SharedString::from(format!(
                                "{} | {} pt | {} | Pos {}%",
                                fam,
                                st.font_size,
                                st.preset.display_name(),
                                st.vertical_pos_percent,
                            ))
                        })
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .number_of_lines(1u32)
                    .text_size(px(10.0))
                    .tabular_nums()
                    .text_color(move || {
                        theme()
                            .color("hud-muted")
                            .unwrap_or_else(|| theme().muted_foreground)
                    }),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(when(
                            move || store.settings.with(|s| s.player.subtitle_style.bold),
                            || ui_badge("Bold", BadgeTone::Neutral),
                        ))
                        .child(when(
                            move || store.settings.with(|s| s.player.subtitle_style.italic),
                            || ui_badge("Italic", BadgeTone::Primary),
                        ))
                        .child(when(
                            move || store.active_secondary_caption_lang.with(Option::is_some),
                            || ui_badge("Dual", BadgeTone::Success),
                        )),
                ),
        )
        // Optional Secondary Dual Subtitle position preview
        .child(dynamic(move || {
            store.active_secondary_caption_lang.get().map(|lang| {
                view()
                    .absolute()
                    .left_0()
                    .right_0()
                    .px_3()
                    .items_center()
                    .pointer_events(PointerEvents::None)
                    .style_with(move |s| {
                        let sec_pos = store
                            .settings
                            .with(|cfg| cfg.player.subtitle_style.secondary_pos_percent);
                        let top_px = 24.0 + (f32::from(sec_pos) / 100.0) * 56.0;
                        s.top(px(top_px))
                    })
                    .child(
                        view()
                            .px_2()
                            .py(px(1.0))
                            .rounded_sm()
                            .bg(move || {
                                theme()
                                    .color("hud-scrim")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    .opacity(0.68)
                            })
                            .child(
                                text(format!("2nd ({lang}): Secondary dual subtitle line"))
                                    .text_size(px(10.5))
                                    .text_color(move || {
                                        theme()
                                            .color("hud-muted")
                                            .unwrap_or_else(|| theme().muted_foreground)
                                    }),
                            ),
                    )
            })
        }))
        // Primary 2-line subtitle preview responding live to typography, color, box, alignment & vertical position
        .child(
            view()
                .absolute()
                .left_0()
                .right_0()
                .px_3()
                .pointer_events(PointerEvents::None)
                .style_with(move |s| {
                    let (align_x, vpos) = store.settings.with(|cfg| {
                        (
                            cfg.player.subtitle_style.align_x,
                            cfg.player.subtitle_style.vertical_pos_percent,
                        )
                    });
                    let top_px = 26.0 + (f32::from(vpos) / 100.0) * 44.0;
                    let positioned = s.top(px(top_px));
                    match align_x {
                        SubtitleAlignX::Left => positioned.items_start(),
                        SubtitleAlignX::Center => positioned.items_center(),
                        SubtitleAlignX::Right => positioned.items_end(),
                    }
                })
                .child(
                    view()
                        .max_w(relative(0.96))
                        .style_with(move |s| {
                            let st = store
                                .settings
                                .with(|cfg| cfg.player.subtitle_style.clone());
                            let bg_alpha = f32::from(st.background_opacity) / 100.0;
                            let mut box_s = s
                                .bg(adaptive_color_from_hex(&st.background_color_hex, bg_alpha))
                                .rounded_sm()
                                .px_2()
                                .py(px(2.0));
                            if matches!(st.border_style, SubtitleBorderStyle::BackgroundBox) {
                                box_s = box_s.rounded_md().px_3().py_1();
                            }
                            if !matches!(st.border_style, SubtitleBorderStyle::OutlineAndShadow)
                                && st.border_size > 0.1
                                && st.border_opacity > 0
                            {
                                box_s = box_s
                                    .border(px((st.border_size * 0.45).clamp(0.5, 2.5)))
                                    .border_color(adaptive_color_from_hex(
                                        &st.border_color_hex,
                                        f32::from(st.border_opacity) / 100.0,
                                    ));
                            }
                            box_s
                        })
                        .child(
                            text(
                                "Cinema subtitles stay crisp at every zoom.\nLive preview reflects style, weight, and alignment.",
                            )
                            .style_with(move |s| {
                                let (st, scale_pct) = store.settings.with(|cfg| {
                                    (
                                        cfg.player.subtitle_style.clone(),
                                        cfg.player.caption_font_scale_percent,
                                    )
                                });
                                let preview_px = ((f32::from(st.font_size) * 0.28)
                                    * (f32::from(scale_pct) / 100.0))
                                    .clamp(10.0, 22.0);
                                let fg_alpha = f32::from(st.text_opacity) / 100.0;
                                let mut styled = s
                                    .text_size(px(preview_px))
                                    .text_color(adaptive_color_from_hex(
                                        &st.text_color_hex,
                                        fg_alpha,
                                    ))
                                    .font_weight(if st.bold {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .letter_spacing(px(
                                        (st.letter_spacing * 0.4).clamp(-1.0, 4.0)
                                    ));
                                if let Some(ref fam) = st.font_family {
                                    let trimmed = fam.trim();
                                    if !trimmed.is_empty() {
                                        styled = styled
                                            .font_family(SharedString::from(trimmed.to_owned()));
                                    }
                                }
                                if st.italic {
                                    styled = styled.italic();
                                }
                                styled = match st.align_x {
                                    SubtitleAlignX::Left => styled.text_left(),
                                    SubtitleAlignX::Center => styled.text_center(),
                                    SubtitleAlignX::Right => styled.text_right(),
                                };
                                if st.shadow_offset > 0.1 && st.shadow_opacity > 0 {
                                    styled = styled.text_shadow_md().text_shadow_color(
                                        adaptive_color_from_hex(
                                            &st.shadow_color_hex,
                                            f32::from(st.shadow_opacity) / 100.0,
                                        ),
                                    );
                                } else if st.border_size > 0.1 && st.border_opacity > 0 {
                                    styled = styled.text_shadow_sm().text_shadow_color(
                                        adaptive_color_from_hex(
                                            &st.border_color_hex,
                                            f32::from(st.border_opacity) / 100.0,
                                        ),
                                    );
                                } else {
                                    styled = styled.text_shadow_none();
                                }
                                styled
                            }),
                        ),
                ),
        )
}

fn render_subtitle_picker_popover(store: AppStore, ui_state: WatchUiState) -> View {
    let manifest = store.watch_manifest.get();
    let captions = manifest
        .as_ref()
        .map(|m| m.captions.clone())
        .unwrap_or_default();

    let mut primary_tracks = view().flex_row().flex_wrap().gap_1().child(ui_pill_toggle(
        "Off",
        move || {
            if !store.captions_enabled.get() {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.select_caption_track(None),
    ));

    let mut secondary_tracks = view().flex_row().flex_wrap().gap_1().child(ui_pill_toggle(
        "Off",
        move || {
            if store.active_secondary_caption_lang.with(Option::is_none) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.select_secondary_caption_track(None),
    ));

    for track in &captions {
        let lbl = if track.is_auto_generated {
            format!("{} (Auto)", track.label)
        } else {
            track.label.clone()
        };

        let p_code_stored = stored(track.language_code.clone());
        let p_code_select = track.language_code.clone();
        primary_tracks = primary_tracks.child(ui_pill_toggle(
            lbl.clone(),
            move || {
                let on = store.captions_enabled.get();
                let active = store.active_caption_lang.get();
                if on && p_code_stored.with(|code| active.as_deref() == Some(code.as_str())) {
                    PillState::Selected
                } else {
                    PillState::Inactive
                }
            },
            move || store.select_caption_track(Some(p_code_select.clone())),
        ));

        let s_code_stored = stored(track.language_code.clone());
        let s_code_select = track.language_code.clone();
        secondary_tracks = secondary_tracks.child(ui_pill_toggle(
            lbl,
            move || {
                let active = store.active_secondary_caption_lang.get();
                if s_code_stored.with(|code| active.as_deref() == Some(code.as_str())) {
                    PillState::Selected
                } else {
                    PillState::Inactive
                }
            },
            move || store.select_secondary_caption_track(Some(s_code_select.clone())),
        ));
    }

    let text_swatches: [(&str, &str); 6] = [
        ("White", "#FFFFFF"),
        ("Cinema Yellow", "#FFD84D"),
        ("Warm Cream", "#FFF4D6"),
        ("Sky Cyan", "#7CE8FF"),
        ("Mint Green", "#9CF5B5"),
        ("Soft Amber", "#FDBA74"),
    ];
    let outline_swatches: [(&str, &str); 5] = [
        ("Black", "#000000"),
        ("Deep Navy", "#090D16"),
        ("Charcoal", "#1E293B"),
        ("Dark Umber", "#27170A"),
        ("White", "#FFFFFF"),
    ];
    let box_swatches: [(&str, &str); 4] = [
        ("Pure Black", "#000000"),
        ("Obsidian", "#0A0A0A"),
        ("Midnight Slate", "#0F172A"),
        ("Warm Ink", "#1C1917"),
    ];

    let ext_path_sig = ui_state.ext_sub_path;
    let sub_font_search = ui_state.sub_font_search;
    let installed_fonts = ui_state.installed_fonts;
    let fonts_loading = ui_state.fonts_loading;

    view()
        .w(px(460.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        // Pinned header: Truncating Title + Captions Enabled switch + Close (never clips right edge)
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text("Subtitle Studio")
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .number_of_lines(1u32)
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().popover_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(ui_switch(
                            move || store.captions_enabled.get(),
                            "Enabled",
                            move |on| {
                                if on != store.captions_enabled.get_untracked() {
                                    store.toggle_captions();
                                }
                            },
                        ))
                        .child(ui_button(
                            "Close",
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || {
                                store
                                    .active_enhancement_popover
                                    .set(EnhancementPopover::None)
                            },
                        )),
                ),
        )
        .child(ui_separator())
        // Flush-right scroll body so the scrollbar sits directly at the right edge of the popup
        .child(
            scroll()
                .w_full()
                .max_h(move || {
                    let vh = ui_state.watch_viewport_h.get().max(480.0);
                    Length::from(px((vh - 180.0).clamp(260.0, 500.0)))
                })
                .child(
                    view()
                        .w_full()
                        .pl(px(14.0))
                        .pr(px(18.0))
                        .pt(px(10.0))
                        .pb(px(14.0))
                        .gap_3()
                        // Live Visual Subtitle Preview Box
                        .child(render_subtitle_live_preview(store))
                        // Primary Subtitle Track Selector
                        .child(
                            view()
                                .gap_1()
                                .child(
                                    text("Primary Subtitle Track")
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    scroll()
                                        .w_full()
                                        .max_h(px(88.0))
                                        .child(view().pr(px(14.0)).child(primary_tracks)),
                                ),
                        )
                        // Dual Subtitle (Secondary Track) + Load 2nd File + Offline Whisper STT
                        .child(
                            view()
                                .gap_2()
                                .child(
                                    text("Dual Subtitle (Secondary Track)")
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    scroll()
                                        .w_full()
                                        .max_h(px(88.0))
                                        .child(view().pr(px(14.0)).child(secondary_tracks)),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .child(ui_button(
                                            "Load 2nd File...",
                                            ButtonVariant::Outline,
                                            ControlSize::Xs,
                                            move || store.load_secondary_subtitle_file(),
                                        ))
                                        .child(ui_button(
                                            move || {
                                                if store.whisper_busy.get() {
                                                    SharedString::from("Transcribing...")
                                                } else {
                                                    SharedString::from("Generate Offline (Whisper)")
                                                }
                                            },
                                            ButtonVariant::Secondary,
                                            ControlSize::Xs,
                                            move || store.generate_whisper_subtitles(None),
                                        )),
                                ),
                        )
                        // External .srt / .vtt / .ass primary subtitle path input + file picker
                        .child(
                            view()
                                .gap_1()
                                .child(
                                    text("Load External Subtitles (.srt / .vtt / .ass)")
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            ui_input(
                                                ext_path_sig,
                                                "Local .srt / .vtt path or URL...".to_owned(),
                                                move |val| {
                                                    store.load_external_subtitle_path(
                                                        val.to_owned(),
                                                    );
                                                    ext_path_sig.set(String::new());
                                                },
                                            )
                                            .flex_1(),
                                        )
                                        .child(ui_button(
                                            "Load",
                                            ButtonVariant::Secondary,
                                            ControlSize::Sm,
                                            move || {
                                                let raw = ext_path_sig.get_untracked();
                                                store.load_external_subtitle_path(raw);
                                                ext_path_sig.set(String::new());
                                            },
                                        ))
                                        .child(ui_button(
                                            "Browse...",
                                            ButtonVariant::Outline,
                                            ControlSize::Sm,
                                            move || store.load_external_subtitle_file(),
                                        )),
                                ),
                        )
                        .child(ui_separator())
                        // Live Subtitle Sync (sub-delay) row
                        .child(
                            view()
                                .gap_2()
                                .child(
                                    text("Live Subtitle Sync (sub-delay)")
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(ui_button(
                                            "-0.5s",
                                            ButtonVariant::Secondary,
                                            ControlSize::Xs,
                                            move || store.adjust_subtitle_delay_ms(-500),
                                        ))
                                        .child(ui_button(
                                            "-0.1s",
                                            ButtonVariant::Secondary,
                                            ControlSize::Xs,
                                            move || store.adjust_subtitle_delay_ms(-100),
                                        ))
                                        .child(
                                            text(move || {
                                                let secs = f64::from(
                                                    store
                                                        .settings
                                                        .with(|s| s.player.subtitle_delay_ms),
                                                ) / 1000.0;
                                                SharedString::from(format!("{secs:+.1}s"))
                                            })
                                            .px_2()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .tabular_nums()
                                            .text_color(move || theme().popover_foreground),
                                        )
                                        .child(ui_button(
                                            "Reset",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.reset_subtitle_delay(),
                                        ))
                                        .child(ui_button(
                                            "+0.1s",
                                            ButtonVariant::Secondary,
                                            ControlSize::Xs,
                                            move || store.adjust_subtitle_delay_ms(100),
                                        ))
                                        .child(ui_button(
                                            "+0.5s",
                                            ButtonVariant::Secondary,
                                            ControlSize::Xs,
                                            move || store.adjust_subtitle_delay_ms(500),
                                        )),
                                ),
                        )
                        .child(ui_separator())
                        // 6 Curated Style Presets + Reset Style
                        .child(
                            view()
                                .gap_2()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            text("Curated Style Presets")
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child(ui_button(
                                            "Reset Style",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.reset_subtitle_style(),
                                        )),
                                )
                                .child(view().flex_row().flex_wrap().gap_1().children(
                                    SubtitleStylePreset::ALL.into_iter().map(move |preset| {
                                        ui_pill_toggle(
                                            preset.display_name(),
                                            move || {
                                                if store.settings.with(|s| {
                                                    s.player.subtitle_style.preset == preset
                                                }) {
                                                    PillState::Selected
                                                } else {
                                                    PillState::Inactive
                                                }
                                            },
                                            move || store.apply_subtitle_style_preset(preset),
                                        )
                                    }),
                                )),
                        )
                        .child(ui_separator())
                        // Searchable Installed System Font Picker for Subtitles
                        .child(
                            view()
                                .gap_2()
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            text("Subtitle Font Family")
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap_1()
                                                .child(ui_pill_toggle(
                                                    "System Default",
                                                    move || {
                                                        if store.settings.with(|s| {
                                                            s.player
                                                                .subtitle_style
                                                                .font_family
                                                                .is_none()
                                                        }) {
                                                            PillState::Selected
                                                        } else {
                                                            PillState::Inactive
                                                        }
                                                    },
                                                    move || {
                                                        store.update_subtitle_style(|st| {
                                                            st.font_family = None;
                                                        });
                                                    },
                                                ))
                                                .child(dynamic(move || {
                                                    let count = installed_fonts.with(Vec::len);
                                                    let busy = fonts_loading.get();
                                                    ui_badge(
                                                        if busy {
                                                            "Scanning...".to_owned()
                                                        } else {
                                                            format!("{count} fonts")
                                                        },
                                                        BadgeTone::Neutral,
                                                    )
                                                })),
                                        ),
                                )
                                .child(
                                    ui_input(
                                        sub_font_search,
                                        "Search installed fonts (or press Enter to apply)..."
                                            .to_owned(),
                                        move |raw| {
                                            let trimmed = raw.trim();
                                            if trimmed.is_empty() {
                                                store.update_subtitle_style(|st| {
                                                    st.font_family = None;
                                                });
                                            } else {
                                                let owned = trimmed.to_owned();
                                                store.update_subtitle_style(|st| {
                                                    st.font_family = Some(owned);
                                                });
                                            }
                                        },
                                    )
                                    .w_full(),
                                )
                                .child(
                                    scroll()
                                        .w_full()
                                        .max_h(px(136.0))
                                        .rounded_lg()
                                        .overflow_hidden()
                                        .border_1()
                                        .border_color(move || theme().border)
                                        .bg(move || theme().background)
                                        .child(dynamic(move || {
                                            let query =
                                                sub_font_search.get().trim().to_ascii_lowercase();
                                            let current = store.settings.with(|s| {
                                                s.player.subtitle_style.font_family.clone()
                                            });
                                            let all = installed_fonts.get();
                                            let mut list =
                                                view().pl_2().pr(px(16.0)).py_2().gap_1();

                                            let is_sys_default = current.is_none();
                                            if query.is_empty() || "system default".contains(&query)
                                            {
                                                list = list.child(
                                                    button()
                                                        .on_press(move || {
                                                            store.update_subtitle_style(|st| {
                                                                st.font_family = None;
                                                            });
                                                        })
                                                        .flex_row()
                                                        .items_center()
                                                        .justify_between()
                                                        .w_full()
                                                        .px_2()
                                                        .py_1()
                                                        .rounded_md()
                                                        .bg(move || {
                                                            if is_sys_default {
                                                                theme().accent
                                                            } else {
                                                                AdaptiveColor::TRANSPARENT
                                                            }
                                                        })
                                                        .hover(|s| s.bg(move || theme().accent))
                                                        .child(
                                                            text("System Default")
                                                                .text_xs()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(move || {
                                                                    theme().foreground
                                                                }),
                                                        )
                                                        .child(is_sys_default.then(|| {
                                                            ui_badge("Active", BadgeTone::Primary)
                                                        })),
                                                );
                                            }

                                            let mut shown = 0usize;
                                            let max_visible =
                                                if query.is_empty() { 100 } else { 200 };
                                            for fam in &all {
                                                if !query.is_empty()
                                                    && !fam.to_ascii_lowercase().contains(&query)
                                                {
                                                    continue;
                                                }
                                                if shown >= max_visible {
                                                    break;
                                                }
                                                shown += 1;
                                                let is_selected = current
                                                    .as_deref()
                                                    .is_some_and(|c| c.eq_ignore_ascii_case(fam));
                                                let fam_apply = fam.clone();
                                                let fam_preview = SharedString::from(fam.clone());
                                                list = list.child(
                                                    button()
                                                        .on_press(move || {
                                                            let next = fam_apply.clone();
                                                            store.update_subtitle_style(|st| {
                                                                st.font_family = Some(next);
                                                            });
                                                        })
                                                        .flex_row()
                                                        .items_center()
                                                        .justify_between()
                                                        .w_full()
                                                        .px_2()
                                                        .py_1()
                                                        .rounded_md()
                                                        .bg(move || {
                                                            if is_selected {
                                                                theme().accent
                                                            } else {
                                                                AdaptiveColor::TRANSPARENT
                                                            }
                                                        })
                                                        .hover(|s| s.bg(move || theme().accent))
                                                        .child(
                                                            text(fam_preview.clone())
                                                                .font_family(fam_preview)
                                                                .text_xs()
                                                                .text_color(move || {
                                                                    theme().foreground
                                                                }),
                                                        )
                                                        .child(is_selected.then(|| {
                                                            ui_badge("Active", BadgeTone::Primary)
                                                        })),
                                                );
                                            }

                                            if shown == 0 && !query.is_empty() {
                                                list = list.child(
                                                    text("No installed font matched. Press Enter above to apply the typed font name.")
                                                        .text_xs()
                                                        .px_2()
                                                        .py_1()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                );
                                            }

                                            list
                                        })),
                                ),
                        )
                        .child(ui_separator())
                        // Typography & Styling Controls: Bold / Italic + Text/Outline/Box Colors + Border Style
                        .child(
                            view()
                                .gap_2()
                                .child(
                                    text("Typography & Colors")
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap_1()
                                                .child(ui_pill_toggle(
                                                    "Bold",
                                                    move || {
                                                        if store.settings.with(|s| {
                                                            s.player.subtitle_style.bold
                                                        }) {
                                                            PillState::Selected
                                                        } else {
                                                            PillState::Inactive
                                                        }
                                                    },
                                                    move || {
                                                        store.update_subtitle_style(|st| {
                                                            st.bold = !st.bold;
                                                        });
                                                    },
                                                ))
                                                .child(ui_pill_toggle(
                                                    "Italic",
                                                    move || {
                                                        if store.settings.with(|s| {
                                                            s.player.subtitle_style.italic
                                                        }) {
                                                            PillState::Selected
                                                        } else {
                                                            PillState::Inactive
                                                        }
                                                    },
                                                    move || {
                                                        store.update_subtitle_style(|st| {
                                                            st.italic = !st.italic;
                                                        });
                                                    },
                                                )),
                                        )
                                        .child(view().flex_row().items_center().gap_1().children(
                                            text_swatches.into_iter().map(move |(name, hex)| {
                                                let is_cur = move || {
                                                    store.settings.with(|s| {
                                                        s.player
                                                            .subtitle_style
                                                            .text_color_hex
                                                            .eq_ignore_ascii_case(hex)
                                                    })
                                                };
                                                button()
                                                    .accessibility_label(SharedString::from(
                                                        format!("Subtitle text color {name}"),
                                                    ))
                                                    .on_press(move || {
                                                        store.update_subtitle_style(|st| {
                                                            st.text_color_hex = hex.to_owned();
                                                        });
                                                    })
                                                    .w(px(22.0))
                                                    .h(px(22.0))
                                                    .rounded_full()
                                                    .bg(adaptive_color_from_hex(hex, 1.0))
                                                    .border_2()
                                                    .border_color(move || {
                                                        if is_cur() {
                                                            theme().primary
                                                        } else {
                                                            theme().border
                                                        }
                                                    })
                                            }),
                                        )),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            view()
                                                .gap_1()
                                                .child(
                                                    text("Outline Color")
                                                        .text_xs()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                )
                                                .child(
                                                    view().flex_row().items_center().gap_1().children(
                                                        outline_swatches.into_iter().map(
                                                            move |(name, hex)| {
                                                                let is_cur = move || {
                                                                    store.settings.with(|s| {
                                                                        s.player
                                                                            .subtitle_style
                                                                            .border_color_hex
                                                                            .eq_ignore_ascii_case(
                                                                                hex,
                                                                            )
                                                                    })
                                                                };
                                                                button()
                                                                    .accessibility_label(
                                                                        SharedString::from(format!(
                                                                            "Subtitle outline color {name}"
                                                                        )),
                                                                    )
                                                                    .on_press(move || {
                                                                        store.update_subtitle_style(
                                                                            |st| {
                                                                                st.border_color_hex =
                                                                                    hex.to_owned();
                                                                            },
                                                                        );
                                                                    })
                                                                    .w(px(20.0))
                                                                    .h(px(20.0))
                                                                    .rounded_full()
                                                                    .bg(adaptive_color_from_hex(
                                                                        hex, 1.0,
                                                                    ))
                                                                    .border_2()
                                                                    .border_color(move || {
                                                                        if is_cur() {
                                                                            theme().primary
                                                                        } else {
                                                                            theme().border
                                                                        }
                                                                    })
                                                            },
                                                        ),
                                                    ),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .gap_1()
                                                .child(
                                                    text("Box Color")
                                                        .text_xs()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                )
                                                .child(
                                                    view().flex_row().items_center().gap_1().children(
                                                        box_swatches.into_iter().map(
                                                            move |(name, hex)| {
                                                                let is_cur = move || {
                                                                    store.settings.with(|s| {
                                                                        s.player
                                                                            .subtitle_style
                                                                            .background_color_hex
                                                                            .eq_ignore_ascii_case(
                                                                                hex,
                                                                            )
                                                                    })
                                                                };
                                                                button()
                                                                    .accessibility_label(
                                                                        SharedString::from(format!(
                                                                            "Subtitle box color {name}"
                                                                        )),
                                                                    )
                                                                    .on_press(move || {
                                                                        store.update_subtitle_style(
                                                                            |st| {
                                                                                st.background_color_hex =
                                                                                    hex.to_owned();
                                                                            },
                                                                        );
                                                                    })
                                                                    .w(px(20.0))
                                                                    .h(px(20.0))
                                                                    .rounded_full()
                                                                    .bg(adaptive_color_from_hex(
                                                                        hex, 1.0,
                                                                    ))
                                                                    .border_2()
                                                                    .border_color(move || {
                                                                        if is_cur() {
                                                                            theme().primary
                                                                        } else {
                                                                            theme().border
                                                                        }
                                                                    })
                                                            },
                                                        ),
                                                    ),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .gap_1()
                                        .child(
                                            text("Border Style")
                                                .text_xs()
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child(view().flex_row().flex_wrap().gap_1().children(
                                            SubtitleBorderStyle::ALL.into_iter().map(move |bs| {
                                                ui_pill_toggle(
                                                    bs.display_name(),
                                                    move || {
                                                        if store.settings.with(|s| {
                                                            s.player.subtitle_style.border_style
                                                                == bs
                                                        }) {
                                                            PillState::Selected
                                                        } else {
                                                            PillState::Inactive
                                                        }
                                                    },
                                                    move || store.set_subtitle_border_style(bs),
                                                )
                                            }),
                                        )),
                                ),
                        )
                        // 14 Precision Subtitle Studio Sliders
                        .child(
                            view()
                                .gap_2()
                                .child(filter_slider_row(
                                    "Font Size",
                                    move || {
                                        SharedString::from(format!(
                                            "{} pt",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.font_size)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.font_size),
                                        )
                                    },
                                    16.0,
                                    96.0,
                                    1.0,
                                    move |v| {
                                        let sz = (v.round() as u16).clamp(16, 96);
                                        store.update_subtitle_style(|st| st.font_size = sz);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Caption Scale",
                                    move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store
                                                .settings
                                                .with(|s| s.player.caption_font_scale_percent)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.caption_font_scale_percent),
                                        )
                                    },
                                    50.0,
                                    300.0,
                                    10.0,
                                    move |v| {
                                        let pct = (v.round() as u16).clamp(50, 300);
                                        store.update_settings(|s| {
                                            s.player.caption_font_scale_percent = pct;
                                        });
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Text Opacity",
                                    move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.text_opacity)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.text_opacity),
                                        )
                                    },
                                    20.0,
                                    100.0,
                                    5.0,
                                    move |v| {
                                        let op = (v.round() as u8).clamp(20, 100);
                                        store.update_subtitle_style(|st| st.text_opacity = op);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Outline Width",
                                    move || {
                                        SharedString::from(format!(
                                            "{:.1} px",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.border_size)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.border_size),
                                        )
                                    },
                                    0.0,
                                    8.0,
                                    0.2,
                                    move |v| {
                                        let w = (v as f32).clamp(0.0, 8.0);
                                        store.update_subtitle_style(|st| st.border_size = w);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Outline Opacity",
                                    move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.border_opacity)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.border_opacity),
                                        )
                                    },
                                    0.0,
                                    100.0,
                                    5.0,
                                    move |v| {
                                        let op = (v.round() as u8).clamp(0, 100);
                                        store.update_subtitle_style(|st| st.border_opacity = op);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Shadow Depth",
                                    move || {
                                        SharedString::from(format!(
                                            "{:.1} px",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.shadow_offset)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.shadow_offset),
                                        )
                                    },
                                    0.0,
                                    8.0,
                                    0.2,
                                    move |v| {
                                        let depth = (v as f32).clamp(0.0, 8.0);
                                        store.update_subtitle_style(|st| st.shadow_offset = depth);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Shadow Opacity",
                                    move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.shadow_opacity)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.shadow_opacity),
                                        )
                                    },
                                    0.0,
                                    100.0,
                                    5.0,
                                    move |v| {
                                        let op = (v.round() as u8).clamp(0, 100);
                                        store.update_subtitle_style(|st| st.shadow_opacity = op);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Edge Blur",
                                    move || {
                                        SharedString::from(format!(
                                            "{:.1}",
                                            store.settings.with(|s| s.player.subtitle_style.blur)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store.settings.with(|s| s.player.subtitle_style.blur),
                                        )
                                    },
                                    0.0,
                                    10.0,
                                    0.2,
                                    move |v| {
                                        let blur = (v as f32).clamp(0.0, 10.0);
                                        store.update_subtitle_style(|st| st.blur = blur);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Box Opacity",
                                    move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store.settings.with(|s| {
                                                s.player.subtitle_style.background_opacity
                                            })
                                        ))
                                    },
                                    move || {
                                        f64::from(store.settings.with(|s| {
                                            s.player.subtitle_style.background_opacity
                                        }))
                                    },
                                    0.0,
                                    100.0,
                                    5.0,
                                    move |v| {
                                        let pct = (v.round() as u8).clamp(0, 100);
                                        store.set_subtitle_background_opacity(pct);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Letter Spacing",
                                    move || {
                                        SharedString::from(format!(
                                            "{:+.1}",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.letter_spacing)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.letter_spacing),
                                        )
                                    },
                                    -2.0,
                                    10.0,
                                    0.2,
                                    move |v| {
                                        let ls = (v as f32).clamp(-2.0, 10.0);
                                        store.update_subtitle_style(|st| st.letter_spacing = ls);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Vertical Position",
                                    move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store.settings.with(|s| {
                                                s.player.subtitle_style.vertical_pos_percent
                                            })
                                        ))
                                    },
                                    move || {
                                        f64::from(store.settings.with(|s| {
                                            s.player.subtitle_style.vertical_pos_percent
                                        }))
                                    },
                                    0.0,
                                    100.0,
                                    1.0,
                                    move |v| {
                                        let pos = (v.round() as u8).clamp(0, 100);
                                        store.update_subtitle_style(|st| {
                                            st.vertical_pos_percent = pos;
                                        });
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Secondary Dual Position",
                                    move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store.settings.with(|s| {
                                                s.player.subtitle_style.secondary_pos_percent
                                            })
                                        ))
                                    },
                                    move || {
                                        f64::from(store.settings.with(|s| {
                                            s.player.subtitle_style.secondary_pos_percent
                                        }))
                                    },
                                    0.0,
                                    100.0,
                                    1.0,
                                    move |v| {
                                        let pos = (v.round() as u8).clamp(0, 100);
                                        store.update_subtitle_style(|st| {
                                            st.secondary_pos_percent = pos;
                                        });
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Margin X",
                                    move || {
                                        SharedString::from(format!(
                                            "{} px",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.margin_x)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.margin_x),
                                        )
                                    },
                                    0.0,
                                    150.0,
                                    5.0,
                                    move |v| {
                                        let mx = (v.round() as u16).clamp(0, 150);
                                        store.update_subtitle_style(|st| st.margin_x = mx);
                                    },
                                ))
                                .child(filter_slider_row(
                                    "Margin Y",
                                    move || {
                                        SharedString::from(format!(
                                            "{} px",
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.margin_y)
                                        ))
                                    },
                                    move || {
                                        f64::from(
                                            store
                                                .settings
                                                .with(|s| s.player.subtitle_style.margin_y),
                                        )
                                    },
                                    0.0,
                                    150.0,
                                    5.0,
                                    move |v| {
                                        let my = (v.round() as u16).clamp(0, 150);
                                        store.update_subtitle_style(|st| st.margin_y = my);
                                    },
                                )),
                        )
                        .child(ui_separator())
                        // Horizontal & Vertical Alignment, ASS Override & Behavior Switches
                        .child(
                            view()
                                .gap_2()
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            view()
                                                .gap_1()
                                                .child(
                                                    text("Horizontal Alignment")
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                )
                                                .child(view().flex_row().flex_wrap().gap_1().children(
                                                    SubtitleAlignX::ALL.into_iter().map(
                                                        move |align| {
                                                            ui_pill_toggle(
                                                                align.display_name(),
                                                                move || {
                                                                    if store.settings.with(|s| {
                                                                        s.player
                                                                            .subtitle_style
                                                                            .align_x
                                                                            == align
                                                                    }) {
                                                                        PillState::Selected
                                                                    } else {
                                                                        PillState::Inactive
                                                                    }
                                                                },
                                                                move || {
                                                                    store.set_subtitle_align_x(
                                                                        align,
                                                                    )
                                                                },
                                                            )
                                                        },
                                                    ),
                                                )),
                                        )
                                        .child(
                                            view()
                                                .gap_1()
                                                .child(
                                                    text("Vertical Anchor")
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                )
                                                .child(view().flex_row().flex_wrap().gap_1().children(
                                                    SubtitleAlignY::ALL.into_iter().map(
                                                        move |align| {
                                                            ui_pill_toggle(
                                                                align.display_name(),
                                                                move || {
                                                                    if store.settings.with(|s| {
                                                                        s.player
                                                                            .subtitle_style
                                                                            .align_y
                                                                            == align
                                                                    }) {
                                                                        PillState::Selected
                                                                    } else {
                                                                        PillState::Inactive
                                                                    }
                                                                },
                                                                move || {
                                                                    store.set_subtitle_align_y(
                                                                        align,
                                                                    )
                                                                },
                                                            )
                                                        },
                                                    ),
                                                )),
                                        ),
                                )
                                .child(
                                    view()
                                        .gap_1()
                                        .child(
                                            text("ASS / SSA Style Override")
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child(view().flex_row().flex_wrap().gap_1().children(
                                            SubtitleAssOverride::ALL.into_iter().map(move |mode| {
                                                ui_pill_toggle(
                                                    mode.display_name(),
                                                    move || {
                                                        if store.settings.with(|s| {
                                                            s.player.subtitle_style.ass_override
                                                                == mode
                                                        }) {
                                                            PillState::Selected
                                                        } else {
                                                            PillState::Inactive
                                                        }
                                                    },
                                                    move || store.set_subtitle_ass_override(mode),
                                                )
                                            }),
                                        )),
                                )
                                .child(ui_switch(
                                    move || {
                                        store
                                            .settings
                                            .with(|s| s.player.subtitle_style.use_margins)
                                    },
                                    "Use Letterbox Margins",
                                    move |on| {
                                        store.update_subtitle_style(|st| st.use_margins = on)
                                    },
                                ))
                                .child(ui_switch(
                                    move || {
                                        store
                                            .settings
                                            .with(|s| s.player.subtitle_style.fix_timing)
                                    },
                                    "Auto-Fix Timing",
                                    move |on| {
                                        store.update_subtitle_style(|st| st.fix_timing = on)
                                    },
                                )),
                        ),
                ),
        )
}

fn render_ab_loop_popover(store: AppStore) -> View {
    let repeat_choices: [(Option<u32>, &'static str); 6] = [
        (None, "Infinite"),
        (Some(1), "1"),
        (Some(2), "2"),
        (Some(3), "3"),
        (Some(5), "5"),
        (Some(10), "10"),
    ];

    view()
        .w(px(380.0))
        .p(px(14.0))
        .gap_3()
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .child(popover_header(store, "Precision A-B Loop"))
        .child(
            text(move || {
                let pos = format_duration(store.playback_pos_secs.get().max(0.0) as u64);
                match store.playback.with(|p| p.ab_loop) {
                    Some(ab) => SharedString::from(format!(
                        "Active Range: A {} -> B {}  |  Playhead: {}",
                        format_duration(ab.start.as_secs()),
                        format_duration(ab.end.as_secs()),
                        pos,
                    )),
                    None => SharedString::from(format!("No loop range active  |  Playhead: {pos}")),
                }
            })
            .text_xs()
            .tabular_nums()
            .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(ui_button(
                    "Set Point A",
                    ButtonVariant::Primary,
                    ControlSize::Sm,
                    move || store.set_ab_loop_point_a(),
                ))
                .child(ui_button(
                    "Set Point B",
                    ButtonVariant::Secondary,
                    ControlSize::Sm,
                    move || store.set_ab_loop_point_b(),
                ))
                .child(ui_button(
                    "Clear Loop",
                    ButtonVariant::Outline,
                    ControlSize::Sm,
                    move || store.clear_ab_loop(),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    text("Frame Step:")
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(ui_button(
                    "-1 Frame",
                    ButtonVariant::Ghost,
                    ControlSize::Xs,
                    move || store.step_frame(-1),
                ))
                .child(ui_button(
                    "+1 Frame",
                    ButtonVariant::Ghost,
                    ControlSize::Xs,
                    move || store.step_frame(1),
                )),
        )
        .child(ui_separator())
        .child(
            view()
                .gap_2()
                .child(
                    text("Repeat Count")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .child(view().flex_row().flex_wrap().gap_1().children(
                    repeat_choices.into_iter().map(move |(opt, lbl)| {
                        ui_pill_toggle(
                            lbl,
                            move || {
                                if store.watch_ab_repeats.get() == opt {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || store.set_ab_loop_repeats(opt),
                        )
                    }),
                )),
        )
        .child(ui_separator())
        .child(
            view()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Export A-B Clip (FFmpeg)")
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(when(
                            move || store.clip_export_busy.get(),
                            || ui_badge("Exporting...", BadgeTone::Warning),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(ui_button(
                            "Lossless Video",
                            ButtonVariant::Primary,
                            ControlSize::Xs,
                            move || store.export_ab_clip_dialog(ClipExportFormat::LosslessVideo),
                        ))
                        .child(ui_button(
                            "MP4 Clip",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || store.export_ab_clip_dialog(ClipExportFormat::ReencodedMp4),
                        ))
                        .child(ui_button(
                            "MP3 Audio",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.export_ab_clip_dialog(ClipExportFormat::AudioMp3),
                        ))
                        .child(ui_button(
                            "Opus Audio",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.export_ab_clip_dialog(ClipExportFormat::AudioOpus),
                        ))
                        .child(ui_button(
                            "M4A Audio",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.export_ab_clip_dialog(ClipExportFormat::AudioM4a),
                        )),
                )
                .child(dynamic(move || {
                    let busy = store.clip_export_busy.get();
                    let status = store.clip_export_status.get();
                    let msg = status
                        .or_else(|| busy.then(|| "Exporting A-B clip with FFmpeg...".to_owned()));
                    msg.map(|m| {
                        text(m)
                            .text_xs()
                            .text_color(move || theme().muted_foreground)
                    })
                })),
        )
}

fn render_share_qr_popover(store: AppStore) -> View {
    if store.settings.with(|s| s.distraction.hide_sharing_actions) {
        return view();
    }
    let Some(video) = store.watch_video.get() else {
        return view();
    };
    let vid = video.summary.id.clone();
    let hide_ext = store
        .settings
        .with(|s| s.distraction.hide_external_platform_links);
    let include_ts = store.share_include_timestamp.get();
    let ts_secs = include_ts.then(|| store.playback_pos_secs.get_untracked().max(0.0) as u64);

    let clean_url = match ts_secs.filter(|&t| t > 0) {
        Some(t) => format!("https://www.youtube.com/watch?v={}&t={t}s", vid.as_str()),
        None => format!("https://www.youtube.com/watch?v={}", vid.as_str()),
    };
    let short_url = store.build_share_url(&vid, ts_secs);
    let (mirror_url, mirror_label) = build_mirror_url(store, &vid, ts_secs);

    let clean_copy = clean_url.clone();
    let short_vid = vid.clone();
    let mirror_copy = mirror_url.clone();
    let browser_vid = vid.clone();

    view()
        .w(px(420.0))
        .p(px(14.0))
        .gap_3()
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .child(popover_header(store, "Share, Mirror Links & QR Code"))
        .child(ui_switch(
            move || store.share_include_timestamp.get(),
            move || {
                let t = format_duration(store.playback_pos_secs.get().max(0.0) as u64);
                SharedString::from(format!("Start at current timestamp (?t={t})"))
            },
            move |on| {
                store.share_include_timestamp.set(on);
                store.refresh_share_qr();
            },
        ))
        // Clean Watch URL row
        .child(share_url_row("Clean URL", clean_url, move || {
            drop(set_clipboard_text(clean_copy.clone()));
            store
                .status_toast
                .set(Some("Clean URL copied to clipboard".to_owned()));
        }))
        // Short youtu.be URL row
        .child(share_url_row(
            "Short URL (youtu.be)",
            short_url,
            move || {
                let ts = if store.share_include_timestamp.get_untracked() {
                    Some(store.playback_pos_secs.get_untracked().max(0.0) as u64)
                } else {
                    None
                };
                store.copy_share_url(&short_vid, ts);
            },
        ))
        // Invidious / Piped Mirror Link row
        .child(share_url_row(mirror_label, mirror_url, move || {
            drop(set_clipboard_text(mirror_copy.clone()));
            store
                .status_toast
                .set(Some("Mirror link copied to clipboard".to_owned()));
        }))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child((!hide_ext).then(move || {
                    ui_button(
                        "Open in Browser",
                        ButtonVariant::Secondary,
                        ControlSize::Sm,
                        move || store.open_video_in_browser(&browser_vid),
                    )
                }))
                .child(ui_button(
                    "Reload Video (Keep Time)",
                    ButtonVariant::Outline,
                    ControlSize::Sm,
                    move || store.reload_watch_preserving_time(),
                ))
                .child(ui_button(
                    "Refresh QR",
                    ButtonVariant::Ghost,
                    ControlSize::Sm,
                    move || store.refresh_share_qr(),
                )),
        )
        .child(ui_separator())
        // Pure-Rust SVG QR Code preview
        .child(dynamic(move || {
            let uri_opt = store.share_qr_data_uri.get();
            match uri_opt {
                Some(uri) => view()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        view()
                            .p_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().background)
                            .child(svg(ImageSrc::from(SharedString::from(uri))).size(px(156.0))),
                    )
                    .child(
                        text("Scan to open clean link on another device")
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    )
                    .into_element(),
                None => view()
                    .w_full()
                    .items_center()
                    .child(ui_button(
                        "Generate QR Code",
                        ButtonVariant::Secondary,
                        ControlSize::Sm,
                        move || store.refresh_share_qr(),
                    ))
                    .into_element(),
            }
        }))
}

fn share_url_row(
    label: &'static str,
    url: String,
    on_copy: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .gap_1()
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().background)
                .child(
                    text(url)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .number_of_lines(1u32)
                        .selectable(true)
                        .text_xs()
                        .text_color(move || theme().foreground),
                )
                .child(ui_button(
                    "Copy",
                    ButtonVariant::Secondary,
                    ControlSize::Xs,
                    on_copy,
                )),
        )
}

fn render_sponsor_submit_popover(store: AppStore) -> View {
    let Some(video) = store.watch_video.get() else {
        return view();
    };
    let cid_stored = stored(video.summary.channel_id.clone());
    let cid_switch = video.summary.channel_id.clone();
    let sb_enabled = store.settings.with(|s| s.enrichment.sponsorblock_enabled);
    let segments = store.sponsor_segments.get();
    let highlight_secs = store.sponsor_highlight_secs.get();

    let mut seg_list = view().gap_1();
    if segments.is_empty() {
        seg_list = seg_list.child(
            text("No community SponsorBlock segments loaded for this video.")
                .text_xs()
                .text_color(move || theme().muted_foreground),
        );
    } else {
        for seg in segments {
            let uuid_up = seg.uuid.clone();
            let uuid_down = seg.uuid.clone();
            let jump_ts = seg.start_secs;
            seg_list = seg_list.child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(move || theme().border)
                    .bg(move || theme().background)
                    .child(
                        button()
                            .flex_1()
                            .on_press(move || store.seek_to(jump_ts))
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(ui_badge(
                                sponsor_category_label(seg.category),
                                BadgeTone::Primary,
                            ))
                            .child(
                                text(format!(
                                    "{} - {} ({} votes)",
                                    format_duration(seg.start_secs.max(0.0) as u64),
                                    format_duration(seg.end_secs.max(0.0) as u64),
                                    seg.votes,
                                ))
                                .text_xs()
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(ui_button(
                                "+1",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || {
                                    store.vote_sponsor_segment(&uuid_up, SponsorVoteKind::Upvote);
                                },
                            ))
                            .child(ui_button(
                                "-1",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || {
                                    store.vote_sponsor_segment(
                                        &uuid_down,
                                        SponsorVoteKind::Downvote,
                                    );
                                },
                            )),
                    ),
            );
        }
    }

    view()
        .w(px(420.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .child(popover_header(
                    store,
                    "SponsorBlock: Whitelist, Vote & Submit",
                )),
        )
        .child(ui_separator())
        .child(
            scroll().w_full().max_h(px(460.0)).child(
                view()
                    .w_full()
                    .pl(px(14.0))
                    .pr(px(18.0))
                    .pt(px(10.0))
                    .pb(px(14.0))
                    .gap_3()
                    .child(ui_switch(
                        move || {
                            cid_stored.with(|c| {
                                store.channel_overrides.with(|map| {
                                    map.get(c.as_str())
                                        .is_some_and(|ov| ov.exclude_sponsorblock)
                                })
                            })
                        },
                        "Exclude this channel from SponsorBlock",
                        move |_| store.toggle_channel_sponsorblock_whitelist(&cid_switch),
                    ))
                    .child(highlight_secs.map(|ts| {
                        ui_button(
                            format!(
                                "Jump to Highlight ({})",
                                format_duration(ts.max(0.0) as u64)
                            ),
                            ButtonVariant::Primary,
                            ControlSize::Sm,
                            move || store.jump_to_sponsor_highlight(),
                        )
                    }))
                    .child(ui_separator())
                    .child(
                        text("Loaded Segments (click timestamp to seek, vote to verify)")
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().muted_foreground),
                    )
                    .child(seg_list)
                    .child(ui_separator())
                    .child(
                        view()
                            .gap_2()
                            .child(
                                text("Opt-In Submit New Segment")
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().popover_foreground),
                            )
                            .child((!sb_enabled).then(|| {
                                text("Enable SponsorBlock in Settings -> Enrichment to submit or vote.")
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground)
                            }))
                            .child(view().flex_row().flex_wrap().gap_1().children(
                                SponsorCategory::ALL.into_iter().map(move |cat| {
                                    ui_pill_toggle(
                                        sponsor_category_label(cat),
                                        move || {
                                            if store.sponsor_submit_category.get() == cat {
                                                PillState::Selected
                                            } else {
                                                PillState::Inactive
                                            }
                                        },
                                        move || store.sponsor_submit_category.set(cat),
                                    )
                                }),
                            ))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        ui_input(
                                            store.sponsor_submit_start,
                                            "Start (s)".to_owned(),
                                            |_| {},
                                        )
                                        .flex_1(),
                                    )
                                    .child(ui_button(
                                        "Now",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || {
                                            let pos = store.playback_pos_secs.get_untracked().max(0.0);
                                            store.sponsor_submit_start.set(format!("{pos:.1}"));
                                        },
                                    ))
                                    .child(
                                        ui_input(
                                            store.sponsor_submit_end,
                                            "End (s)".to_owned(),
                                            |_| {},
                                        )
                                        .flex_1(),
                                    )
                                    .child(ui_button(
                                        "Now",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || {
                                            let pos = store.playback_pos_secs.get_untracked().max(0.0);
                                            store.sponsor_submit_end.set(format!("{pos:.1}"));
                                        },
                                    )),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(ui_button(
                                        "Submit Skip",
                                        ButtonVariant::Primary,
                                        ControlSize::Sm,
                                        move || {
                                            store.submit_sponsor_segment(
                                                SponsorSubmissionAction::Skip,
                                            )
                                        },
                                    ))
                                    .child(ui_button(
                                        "Submit Mute",
                                        ButtonVariant::Secondary,
                                        ControlSize::Sm,
                                        move || {
                                            store.submit_sponsor_segment(
                                                SponsorSubmissionAction::Mute,
                                            )
                                        },
                                    ))
                                    .child(ui_button(
                                        "Submit Highlight",
                                        ButtonVariant::Outline,
                                        ControlSize::Sm,
                                        move || {
                                            store.submit_sponsor_segment(
                                                SponsorSubmissionAction::Poi,
                                            )
                                        },
                                    )),
                            )
                            .child(dynamic(move || {
                                store.sponsor_submit_status.get().map(|msg| {
                                    text(msg)
                                        .text_xs()
                                        .text_color(move || theme().muted_foreground)
                                })
                            })),
                    ),
            ),
        )
}

fn render_channel_overrides_popover(store: AppStore) -> View {
    let Some(video) = store.watch_video.get() else {
        return view();
    };
    let cid = video.summary.channel_id.clone();
    let cname = video.summary.channel_name.clone();
    let hide_uploader = store.settings.with(|s| s.parental.hide_uploader_names);

    let speed_choices: [(Option<f32>, &'static str); 7] = [
        (None, "Inherit"),
        (Some(0.75), "0.75x"),
        (Some(1.0), "1.0x"),
        (Some(1.25), "1.25x"),
        (Some(1.5), "1.5x"),
        (Some(1.75), "1.75x"),
        (Some(2.0), "2.0x"),
    ];
    let tri_choices: [(Option<bool>, &'static str); 3] = [
        (None, "Inherit"),
        (Some(false), "Show"),
        (Some(true), "Hide"),
    ];

    let cid_stored = stored(cid);

    view()
        .w(px(390.0))
        .p(px(14.0))
        .gap_3()
        .rounded(px(10.0))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .child(popover_header(store, "Per-Channel Overrides"))
        .child((!hide_uploader).then(|| {
            text(format!("Rules for {cname}"))
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
        // Custom Default Speed
        .child(
            view()
                .gap_1()
                .child(
                    text("Custom Default Playback Speed")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .child(view().flex_row().flex_wrap().gap_1().children(
                    speed_choices.into_iter().map(move |(opt_rate, lbl)| {
                        ui_pill_toggle(
                            lbl,
                            move || {
                                let cur = cid_stored.with(|c| {
                                    store
                                        .channel_overrides
                                        .with(|m| m.get(c.as_str()).and_then(|o| o.playback_rate))
                                });
                                let matched = match (cur, opt_rate) {
                                    (None, None) => true,
                                    (Some(a), Some(b)) => (a - b).abs() < 0.02,
                                    _ => false,
                                };
                                if matched {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || {
                                let mut ov = cid_stored.with(|c| store.get_channel_override(c));
                                ov.playback_rate = opt_rate;
                                store.set_channel_override(ov);
                            },
                        )
                    }),
                )),
        )
        // SponsorBlock Whitelist
        .child(ui_switch(
            move || {
                cid_stored.with(|c| {
                    store
                        .channel_overrides
                        .with(|m| m.get(c.as_str()).is_some_and(|ov| ov.exclude_sponsorblock))
                })
            },
            "Exclude this channel from SponsorBlock",
            move |on| {
                let mut ov = cid_stored.with(|c| store.get_channel_override(c));
                ov.exclude_sponsorblock = on;
                store.set_channel_override(ov);
            },
        ))
        // Hide Shorts override
        .child(
            view()
                .gap_1()
                .child(
                    text("Shorts from this Channel")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .child(view().flex_row().flex_wrap().gap_1().children(
                    tri_choices.into_iter().map(move |(opt_val, lbl)| {
                        ui_pill_toggle(
                            lbl,
                            move || {
                                let cur = cid_stored.with(|c| {
                                    store
                                        .channel_overrides
                                        .with(|m| m.get(c.as_str()).and_then(|o| o.hide_shorts))
                                });
                                if cur == opt_val {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || {
                                let mut ov = cid_stored.with(|c| store.get_channel_override(c));
                                ov.hide_shorts = opt_val;
                                store.set_channel_override(ov);
                            },
                        )
                    }),
                )),
        )
        // Hide Live override
        .child(
            view()
                .gap_1()
                .child(
                    text("Live Streams from this Channel")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .child(view().flex_row().flex_wrap().gap_1().children(
                    tri_choices.into_iter().map(move |(opt_val, lbl)| {
                        ui_pill_toggle(
                            lbl,
                            move || {
                                let cur = cid_stored.with(|c| {
                                    store
                                        .channel_overrides
                                        .with(|m| m.get(c.as_str()).and_then(|o| o.hide_live))
                                });
                                if cur == opt_val {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || {
                                let mut ov = cid_stored.with(|c| store.get_channel_override(c));
                                ov.hide_live = opt_val;
                                store.set_channel_override(ov);
                            },
                        )
                    }),
                )),
        )
        .child(ui_separator())
        .child(ui_button(
            "Reset Channel Overrides",
            ButtonVariant::Outline,
            ControlSize::Xs,
            move || {
                let reset_ov = cid_stored.with(|c| ChannelFilterOverride::inherit_all(c.clone()));
                store.set_channel_override(reset_ov);
            },
        ))
}

const fn eq_band_label(hz: u16) -> &'static str {
    match hz {
        32 => "32 Hz",
        64 => "64 Hz",
        125 => "125 Hz",
        250 => "250 Hz",
        500 => "500 Hz",
        1_000 => "1 kHz",
        2_000 => "2 kHz",
        4_000 => "4 kHz",
        8_000 => "8 kHz",
        16_000 => "16 kHz",
        _ => "EQ Band",
    }
}

fn render_audio_boost_popover(store: AppStore) -> View {
    view()
        .w(px(390.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        // Pinned Header row: Title + Reset + Enabled switch
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text("Audio Booster & 10-Band EQ")
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .number_of_lines(1u32)
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().popover_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(ui_button(
                            "Reset",
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || store.reset_audio_enhancement(),
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.audio.boost_enabled)
                            },
                            "Enabled",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.audio.boost_enabled = on;
                                });
                            },
                        )),
                ),
        )
        .child(ui_separator())
        // Flush-right scroll body containing Volume Boost, 10-Band EQ, Mono Downmix & Audio Sync
        .child(
            scroll().w_full().max_h(px(460.0)).child(
                view()
                    .w_full()
                    .pl(px(14.0))
                    .pr(px(18.0))
                    .pt(px(10.0))
                    .pb(px(14.0))
                    .gap_3()
                    // Hero gain readout with dB equivalent and WCAG-safe warning/high-gain badge
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                text(move || {
                                    let g = store
                                        .settings
                                        .with(|s| s.player.enhancements.audio.volume_boost);
                                    let db = 20.0 * g.max(0.01).log10();
                                    SharedString::from(format!("{g:.1}x  (+{db:.1} dB)"))
                                })
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || {
                                    let g = store
                                        .settings
                                        .with(|s| s.player.enhancements.audio.volume_boost);
                                    if g > 7.0 {
                                        theme().destructive
                                    } else if g > 3.5 {
                                        theme()
                                            .color("warning")
                                            .unwrap_or_else(|| theme().popover_foreground)
                                    } else {
                                        theme().popover_foreground
                                    }
                                }),
                            )
                            .child(dynamic(move || {
                                let (g, lim) = store.settings.with(|s| {
                                    (
                                        s.player.enhancements.audio.volume_boost,
                                        s.player.enhancements.audio.compressor_limiter,
                                    )
                                });
                                if g > 7.0 {
                                    ui_badge("High Gain", BadgeTone::Danger)
                                } else if lim {
                                    ui_badge("Limiter Active", BadgeTone::Success)
                                } else {
                                    ui_badge("Unclamped", BadgeTone::Warning)
                                }
                            })),
                    )
                    // Volume Boost slider (1.0x..10.0x)
                    .child(
                        view()
                            .gap_1()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        text("Volume Boost (1x - 10x)")
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    )
                                    .child(
                                        text(move || {
                                            SharedString::from(format!(
                                                "{:.1}x",
                                                store.settings.with(|s| {
                                                    s.player.enhancements.audio.volume_boost
                                                })
                                            ))
                                        })
                                        .text_xs()
                                        .tabular_nums()
                                        .text_color(move || theme().popover_foreground),
                                    ),
                            )
                            .child(ui_slider(
                                move || {
                                    f64::from(
                                        store
                                            .settings
                                            .with(|s| s.player.enhancements.audio.volume_boost),
                                    )
                                },
                                1.0,
                                10.0,
                                0.1,
                                "Volume boost multiplier",
                                move |v| {
                                    let gain = (v as f32).clamp(1.0, 10.0);
                                    store.update_settings(|s| {
                                        s.player.enhancements.audio.volume_boost = gain;
                                        if gain > 1.01 {
                                            s.player.enhancements.audio.boost_enabled = true;
                                        }
                                    });
                                },
                            )),
                    )
                    // 5 quick-step boost pills
                    .child(
                        view().flex_row().flex_wrap().gap_1().children(
                            [
                                (1.0f32, "1x"),
                                (1.5, "1.5x"),
                                (2.5, "2.5x"),
                                (5.0, "5x"),
                                (10.0, "10x"),
                            ]
                            .into_iter()
                            .map(move |(lvl, lbl)| {
                                ui_pill_toggle(
                                    lbl,
                                    move || {
                                        let cur = store
                                            .settings
                                            .with(|s| s.player.enhancements.audio.volume_boost);
                                        if (cur - lvl).abs() < 0.12 {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || {
                                        store.update_settings(|s| {
                                            s.player.enhancements.audio.volume_boost = lvl;
                                            s.player.enhancements.audio.boost_enabled = lvl > 1.01;
                                        });
                                    },
                                )
                            }),
                        ),
                    )
                    // Bass Boost slider (0..+12 dB)
                    .child(
                        view()
                            .gap_1()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        text("Bass Boost (Low-Shelf 120 Hz)")
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    )
                                    .child(
                                        text(move || {
                                            SharedString::from(format!(
                                                "+{:.1} dB",
                                                store.settings.with(|s| {
                                                    s.player.enhancements.audio.bass_boost_db
                                                })
                                            ))
                                        })
                                        .text_xs()
                                        .tabular_nums()
                                        .text_color(move || theme().popover_foreground),
                                    ),
                            )
                            .child(ui_slider(
                                move || {
                                    f64::from(
                                        store
                                            .settings
                                            .with(|s| s.player.enhancements.audio.bass_boost_db),
                                    )
                                },
                                0.0,
                                12.0,
                                0.5,
                                "Bass boost decibels",
                                move |v| {
                                    store.update_settings(|s| {
                                        s.player.enhancements.audio.bass_boost_db =
                                            (v as f32).clamp(0.0, 12.0);
                                    });
                                },
                            )),
                    )
                    .child(ui_separator())
                    // Anti-clipping compressor limiter switch
                    .child(
                        view()
                            .gap_1()
                            .child(ui_switch(
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.audio.compressor_limiter)
                                },
                                "Peak Limiter (-0.5 dBTP)",
                                move |on| {
                                    store.update_settings(|s| {
                                        s.player.enhancements.audio.compressor_limiter = on;
                                    });
                                },
                            ))
                            .child(
                                text("Prevents distortion and speaker clipping up to 10x gain.")
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            ),
                    )
                    .child(ui_separator())
                    // 10-Band Parametric Equalizer & Stereo-to-Mono Downmix
                    .child(
                        view()
                            .gap_2()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        text("10-Band Parametric Equalizer")
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().popover_foreground),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap_1()
                                            .child(ui_button(
                                                "Reset EQ",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || store.reset_audio_equalizer(),
                                            ))
                                            .child(ui_switch(
                                                move || {
                                                    store.settings.with(|s| {
                                                        s.player.enhancements.equalizer.enabled
                                                    })
                                                },
                                                "EQ",
                                                move |on| store.set_audio_eq_enabled(on),
                                            )),
                                    ),
                            )
                            .child(ui_switch(
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.equalizer.mono_downmix)
                                },
                                "Stereo-to-Mono Downmix",
                                move |on| store.set_audio_mono_downmix(on),
                            ))
                            .child(
                                view().flex_row().flex_wrap().gap_1().children(
                                    AudioEqPreset::ALL
                                        .into_iter()
                                        .filter(|p| *p != AudioEqPreset::Custom)
                                        .map(move |preset| {
                                            ui_pill_toggle(
                                                preset.display_name(),
                                                move || {
                                                    if store.settings.with(|s| {
                                                        s.player.enhancements.equalizer.preset
                                                            == preset
                                                    }) {
                                                        PillState::Selected
                                                    } else {
                                                        PillState::Inactive
                                                    }
                                                },
                                                move || store.apply_audio_eq_preset(preset),
                                            )
                                        }),
                                ),
                            )
                            .child(view().gap_2().children(
                                AUDIO_EQ_BAND_FREQS_HZ.into_iter().enumerate().map(
                                    move |(idx, hz)| {
                                        filter_slider_row(
                                            eq_band_label(hz),
                                            move || {
                                                let db = store.settings.with(|s| {
                                                    s.player
                                                        .enhancements
                                                        .equalizer
                                                        .bands_db
                                                        .get(idx)
                                                        .copied()
                                                        .unwrap_or(0.0)
                                                });
                                                SharedString::from(format!("{db:+.1} dB"))
                                            },
                                            move || {
                                                f64::from(store.settings.with(|s| {
                                                    s.player
                                                        .enhancements
                                                        .equalizer
                                                        .bands_db
                                                        .get(idx)
                                                        .copied()
                                                        .unwrap_or(0.0)
                                                }))
                                            },
                                            -12.0,
                                            12.0,
                                            0.5,
                                            move |v| store.set_audio_eq_band(idx, v as f32),
                                        )
                                    },
                                ),
                            )),
                    )
                    .child(ui_separator())
                    // Quick Audio Sync Delay row
                    .child(
                        view()
                            .gap_2()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        text("Audio Sync Delay")
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().muted_foreground),
                                    )
                                    .child(
                                        text(move || {
                                            let ms =
                                                store.settings.with(|s| s.player.audio_delay_ms);
                                            SharedString::from(format!("{ms:+} ms"))
                                        })
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .tabular_nums()
                                        .text_color(move || theme().popover_foreground),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(ui_button(
                                        "-50 ms",
                                        ButtonVariant::Secondary,
                                        ControlSize::Xs,
                                        move || {
                                            store.update_settings(|s| {
                                                s.player.audio_delay_ms = (s.player.audio_delay_ms
                                                    - 50)
                                                    .clamp(-5000, 5000);
                                            });
                                        },
                                    ))
                                    .child(ui_button(
                                        "0 ms",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || {
                                            store.update_settings(|s| s.player.audio_delay_ms = 0);
                                        },
                                    ))
                                    .child(ui_button(
                                        "+50 ms",
                                        ButtonVariant::Secondary,
                                        ControlSize::Xs,
                                        move || {
                                            store.update_settings(|s| {
                                                s.player.audio_delay_ms = (s.player.audio_delay_ms
                                                    + 50)
                                                    .clamp(-5000, 5000);
                                            });
                                        },
                                    )),
                            ),
                    ),
            ),
        )
}

fn render_video_filters_popover(store: AppStore) -> View {
    let presets: [(&str, VideoFilterPreset); 6] = [
        ("Normal", VideoFilterPreset::Normal),
        ("Warm Night", VideoFilterPreset::WarmNight),
        ("Crisp Clarity", VideoFilterPreset::CrispClarity),
        ("Cinema Contrast", VideoFilterPreset::CinemaContrast),
        ("High Visibility", VideoFilterPreset::HighVisibility),
        ("Noir", VideoFilterPreset::NoirMonochrome),
    ];

    view()
        .w(px(390.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        // Pinned Header + 6 Curated Presets
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Video Filters & Shaders")
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .number_of_lines(1u32)
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().popover_foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .flex_shrink_0()
                                .child(ui_button(
                                    "Reset",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || store.reset_video_filters(),
                                ))
                                .child(ui_switch(
                                    move || {
                                        store
                                            .settings
                                            .with(|s| s.player.enhancements.filters.enabled)
                                    },
                                    "Enabled",
                                    move |on| {
                                        store.update_settings(|s| {
                                            s.player.enhancements.filters.enabled = on;
                                        });
                                    },
                                )),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .children(presets.into_iter().map(move |(label, preset)| {
                            ui_pill_toggle(
                                label,
                                move || {
                                    if store
                                        .settings
                                        .with(|s| s.player.enhancements.filters.preset == preset)
                                    {
                                        PillState::Selected
                                    } else {
                                        PillState::Inactive
                                    }
                                },
                                move || store.apply_filter_preset(preset),
                            )
                        })),
                ),
        )
        .child(ui_separator())
        // Flush-right scroll body: 8 Live Sliders + HDR Tone-Mapping, Debanding & Upscaling Shaders
        .child(
            scroll().w_full().max_h(px(380.0)).child(
                view()
                    .w_full()
                    .pl(px(14.0))
                    .pr(px(18.0))
                    .pt(px(10.0))
                    .pb(px(14.0))
                    .gap_2()
                    .child(filter_slider_row(
                        "Brightness",
                        move || {
                            SharedString::from(format!(
                                "{:.0}%",
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.brightness)
                                    * 100.0
                            ))
                        },
                        move || {
                            f64::from(
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.brightness),
                            )
                        },
                        0.0,
                        2.0,
                        0.02,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.brightness =
                                    (v as f32).clamp(0.0, 2.0);
                            });
                        },
                    ))
                    .child(filter_slider_row(
                        "Contrast",
                        move || {
                            SharedString::from(format!(
                                "{:.0}%",
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.contrast)
                                    * 100.0
                            ))
                        },
                        move || {
                            f64::from(
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.contrast),
                            )
                        },
                        0.0,
                        2.0,
                        0.02,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.contrast = (v as f32).clamp(0.0, 2.0);
                            });
                        },
                    ))
                    .child(filter_slider_row(
                        "Saturation",
                        move || {
                            SharedString::from(format!(
                                "{:.0}%",
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.saturation)
                                    * 100.0
                            ))
                        },
                        move || {
                            f64::from(
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.saturation),
                            )
                        },
                        0.0,
                        2.0,
                        0.02,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.saturation =
                                    (v as f32).clamp(0.0, 2.0);
                            });
                        },
                    ))
                    .child(filter_slider_row(
                        "Hue Rotate",
                        move || {
                            SharedString::from(format!(
                                "{:.0} deg",
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.hue_deg)
                            ))
                        },
                        move || {
                            f64::from(
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.hue_deg),
                            )
                        },
                        -180.0,
                        180.0,
                        1.0,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.hue_deg =
                                    (v as f32).clamp(-180.0, 180.0);
                            });
                        },
                    ))
                    .child(filter_slider_row(
                        "Blur",
                        move || {
                            SharedString::from(format!(
                                "{:.1} px",
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.blur_px)
                            ))
                        },
                        move || {
                            f64::from(
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.blur_px),
                            )
                        },
                        0.0,
                        10.0,
                        0.5,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.blur_px = (v as f32).clamp(0.0, 10.0);
                            });
                        },
                    ))
                    .child(filter_slider_row(
                        "Grayscale",
                        move || {
                            SharedString::from(format!(
                                "{:.0}%",
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.grayscale)
                                    * 100.0
                            ))
                        },
                        move || {
                            f64::from(
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.grayscale),
                            )
                        },
                        0.0,
                        1.0,
                        0.05,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.grayscale =
                                    (v as f32).clamp(0.0, 1.0);
                            });
                        },
                    ))
                    .child(filter_slider_row(
                        "Sepia",
                        move || {
                            SharedString::from(format!(
                                "{:.0}%",
                                store.settings.with(|s| s.player.enhancements.filters.sepia)
                                    * 100.0
                            ))
                        },
                        move || {
                            f64::from(store.settings.with(|s| s.player.enhancements.filters.sepia))
                        },
                        0.0,
                        1.0,
                        0.05,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.sepia = (v as f32).clamp(0.0, 1.0);
                            });
                        },
                    ))
                    .child(filter_slider_row(
                        "Invert",
                        move || {
                            SharedString::from(format!(
                                "{:.0}%",
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.invert)
                                    * 100.0
                            ))
                        },
                        move || {
                            f64::from(
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.filters.invert),
                            )
                        },
                        0.0,
                        1.0,
                        0.05,
                        move |v| {
                            store.update_settings(|s| {
                                s.player.enhancements.filters.enabled = true;
                                s.player.enhancements.filters.preset = VideoFilterPreset::Custom;
                                s.player.enhancements.filters.invert = (v as f32).clamp(0.0, 1.0);
                            });
                        },
                    ))
                    .child(ui_separator())
                    // HDR Tone-Mapping, Debanding & Upscaling Shaders
                    .child(
                        view()
                            .gap_2()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        text("HDR Tone-Mapping & Upscaling Shaders")
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().popover_foreground),
                                    )
                                    .child(ui_button(
                                        "Reset Shaders",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.reset_video_shaders(),
                                    )),
                            )
                            .child(
                                view()
                                    .gap_1()
                                    .child(
                                        text("HDR Tone-Mapping")
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    )
                                    .child(view().flex_row().flex_wrap().gap_1().children(
                                        HdrToneMappingMode::ALL.into_iter().map(move |mode| {
                                            ui_pill_toggle(
                                                mode.display_name(),
                                                move || {
                                                    if store.settings.with(|s| {
                                                        s.player
                                                            .enhancements
                                                            .shaders
                                                            .hdr_tone_mapping
                                                            == mode
                                                    }) {
                                                        PillState::Selected
                                                    } else {
                                                        PillState::Inactive
                                                    }
                                                },
                                                move || store.set_hdr_tone_mapping(mode),
                                            )
                                        }),
                                    )),
                            )
                            .child(
                                view()
                                    .gap_1()
                                    .child(
                                        text("Upscale / CAS Sharpen Preset")
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    )
                                    .child(view().flex_row().flex_wrap().gap_1().children(
                                        VideoUpscalePreset::ALL.into_iter().map(move |preset| {
                                            ui_pill_toggle(
                                                preset.display_name(),
                                                move || {
                                                    if store.settings.with(|s| {
                                                        s.player.enhancements.shaders.upscale_preset
                                                            == preset
                                                    }) {
                                                        PillState::Selected
                                                    } else {
                                                        PillState::Inactive
                                                    }
                                                },
                                                move || store.set_video_upscale_preset(preset),
                                            )
                                        }),
                                    )),
                            )
                            .child(filter_slider_row(
                                "Manual Sharpen",
                                move || {
                                    SharedString::from(format!(
                                        "{:.0}%",
                                        store.settings.with(|s| {
                                            s.player.enhancements.shaders.sharpen_amount
                                        }) * 100.0
                                    ))
                                },
                                move || {
                                    f64::from(
                                        store
                                            .settings
                                            .with(|s| s.player.enhancements.shaders.sharpen_amount),
                                    ) * 100.0
                                },
                                0.0,
                                100.0,
                                5.0,
                                move |v| store.set_video_sharpen_amount((v / 100.0) as f32),
                            ))
                            .child(ui_switch(
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.shaders.deband_enabled)
                                },
                                "Real-Time Debanding",
                                move |on| store.set_video_deband(on),
                            ))
                            .child(ui_switch(
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.shaders.icc_profile_auto)
                                },
                                "Auto ICC Display Profile",
                                move |on| store.set_video_icc_auto(on),
                            )),
                    ),
            ),
        )
}

fn filter_slider_row(
    label: &'static str,
    readout: impl Fn() -> SharedString + 'static,
    value: impl Fn() -> f64 + Copy + 'static,
    min: f64,
    max: f64,
    step: f64,
    on_change: impl Fn(f64) + 'static,
) -> impl IntoElement {
    view()
        .gap_1()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(label)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(readout)
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().popover_foreground),
                ),
        )
        .child(ui_slider(value, min, max, step, label, on_change))
}

const fn filter_short_name(preset: VideoFilterPreset) -> &'static str {
    match preset {
        VideoFilterPreset::Normal => "Normal",
        VideoFilterPreset::WarmNight => "Warm",
        VideoFilterPreset::CrispClarity => "Crisp",
        VideoFilterPreset::CinemaContrast => "Cinema",
        VideoFilterPreset::HighVisibility => "Bright",
        VideoFilterPreset::NoirMonochrome => "Noir",
        VideoFilterPreset::Custom => "Custom",
    }
}

fn render_watch_metadata(
    store: AppStore,
    video: &ecclesia_tube_core::VideoDetails,
    prefs: WatchMetaPrefs,
    ui_state: WatchUiState,
) -> View {
    let dearrow_enabled = prefs.dearrow_titles_enabled && prefs.dearrow_apply_on_watch_page;
    let dearrow_title = store
        .dearrow
        .with(|d| d.as_ref().and_then(|b| b.title.clone()));
    let show_orig = store.show_original_title.get();
    let effective_title = if dearrow_enabled && !show_orig {
        dearrow_title.unwrap_or_else(|| video.summary.title.clone())
    } else {
        video.summary.title.clone()
    };
    let display_title = format_display_title(&effective_title, prefs.calm_titles);

    let summary_queue = video.summary.clone();
    let summary_play_next = video.summary.clone();
    let summary_bookmark = video.summary.clone();
    let summary_picker = video.summary.clone();
    let summary_dl = video.summary.clone();
    let summary_dl_audio = video.summary.clone();
    let cid = video.summary.channel_id.clone();
    let cname = video.summary.channel_name.clone();
    let cid_sub = cid.clone();
    let cname_sub = cname.clone();
    let cid_override = cid.clone();
    let channel_avatar = video.channel_avatar_url.clone();
    let channel_verified = video.channel_verified;
    let parental_unlocked = store.parental_unlocked.get();

    let is_subscribed = store
        .subscriptions
        .with(|subs| subs.iter().any(|s| s.channel_id == cid));
    let hide_unsub = is_subscribed && prefs.hide_unsubscribe_button && !parental_unlocked;
    let disable_ch_links = prefs.disable_channel_links && !parental_unlocked;
    let ryd_enabled = prefs.return_dislikes_enabled && !prefs.hide_like_counts;
    let dislike_stats = store.dislike_stats.get();
    let focus_on = store.focus_mode.get();
    let comments_in_drawer = prefs.comments_beside_video && store.context_drawer_open.get();

    view()
        .gap_3()
        // Title + DeArrow original toggle
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(display_title)
                        .w_full()
                        .role(AccessibilityRole::Header)
                        .selectable(true)
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(dearrow_enabled.then(|| {
                    ui_pill_toggle(
                        if show_orig {
                            "Original Title"
                        } else {
                            "DeArrow Clean Title"
                        },
                        move || {
                            if store.show_original_title.get() {
                                PillState::Inactive
                            } else {
                                PillState::Selected
                            }
                        },
                        move || store.show_original_title.update(|v| *v = !*v),
                    )
                })),
        )
        // Channel row (with Per-Channel Overrides popover button) + wrapping Watch action strip
        .child(
            view()
                .w_full()
                .gap_2()
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child((!prefs.hide_uploader_names).then(|| {
                            let avatar_el = channel_avatar.map(|url| {
                                image(url)
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded_full()
                                    .object_fit(ResizeMode::Cover)
                            });
                            let name_el = if disable_ch_links {
                                text(video.summary.channel_name.clone())
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().foreground)
                                    .into_element()
                            } else {
                                ui_button(
                                    SharedString::from(video.summary.channel_name.clone()),
                                    ButtonVariant::Secondary,
                                    ControlSize::Sm,
                                    move || store.open_channel(cid.clone(), Some(cname.clone())),
                                )
                                .into_element()
                            };
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(avatar_el)
                                .child(name_el)
                                .child(
                                    channel_verified
                                        .then(|| ui_badge("Verified", BadgeTone::Success)),
                                )
                        }))
                        .child((!hide_unsub).then(move || {
                            ui_button(
                                if is_subscribed {
                                    "Subscribed"
                                } else {
                                    "Subscribe"
                                },
                                if is_subscribed {
                                    ButtonVariant::Outline
                                } else {
                                    ButtonVariant::Primary
                                },
                                ControlSize::Sm,
                                move || {
                                    store.toggle_subscription(cid_sub.clone(), cname_sub.clone());
                                },
                            )
                        }))
                        .child(ui_pill_toggle(
                            move || {
                                let has_ov = store.channel_overrides.with(|m| {
                                    m.get(cid_override.as_str()).is_some_and(|o| {
                                        o.playback_rate.is_some()
                                            || o.exclude_sponsorblock
                                            || o.hide_shorts.is_some()
                                            || o.hide_live.is_some()
                                    })
                                });
                                if has_ov {
                                    SharedString::from("Channel Overrides *")
                                } else {
                                    SharedString::from("Channel Overrides")
                                }
                            },
                            move || {
                                if store.active_enhancement_popover.get()
                                    == EnhancementPopover::ChannelOverrides
                                {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || toggle_popover(store, EnhancementPopover::ChannelOverrides),
                        ))
                        .child(
                            (!prefs.hide_view_counts)
                                .then_some(video.summary.view_count)
                                .flatten()
                                .map(|v| {
                                    text(format!("{} views", format_compact_count(v)))
                                        .text_xs()
                                        .tabular_nums()
                                        .text_color(move || theme().muted_foreground)
                                }),
                        )
                        .child(
                            (!prefs.hide_like_counts)
                                .then_some(video.like_count)
                                .flatten()
                                .map(|likes| {
                                    text(format!("{} likes", format_compact_count(likes)))
                                        .text_xs()
                                        .tabular_nums()
                                        .text_color(move || theme().muted_foreground)
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(ui_button(
                            "+ Queue",
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.enqueue_video(summary_queue.clone()),
                        ))
                        .child(ui_button(
                            "Play Next",
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.play_next_insert(summary_play_next.clone()),
                        ))
                        .child(ui_button(
                            "Bookmark",
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.quick_bookmark(summary_bookmark.clone()),
                        ))
                        .child(ui_button(
                            "Playlists...",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || store.open_playlist_picker(summary_picker.clone()),
                        ))
                        .child(ui_button(
                            "Download Video",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || {
                                store.enqueue_download(
                                    &summary_dl,
                                    DownloadKind::VideoAndAudio,
                                    MediaQuality::P1080,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Download Audio",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || {
                                store.enqueue_download(
                                    &summary_dl_audio,
                                    DownloadKind::AudioOnly,
                                    MediaQuality::Auto,
                                );
                            },
                        ))
                        .child(
                            (prefs.watched_progress_mode == WatchedProgressMode::Manual).then(
                                move || {
                                    ui_button(
                                        "Save Progress",
                                        ButtonVariant::Secondary,
                                        ControlSize::Sm,
                                        move || store.save_current_watch_progress(),
                                    )
                                },
                            ),
                        )
                        .child((!prefs.hide_sharing_actions).then(move || {
                            ui_button(
                                "Share & QR",
                                ButtonVariant::Ghost,
                                ControlSize::Sm,
                                move || toggle_popover(store, EnhancementPopover::ShareAndQr),
                            )
                        }))
                        .child(ui_button(
                            "Reload",
                            ButtonVariant::Ghost,
                            ControlSize::Sm,
                            move || store.reload_watch_preserving_time(),
                        ))
                        .child(
                            button()
                                .accessibility_label(move || Some(store.tr("drawer.toggle")))
                                .selected(move || store.context_drawer_open.get())
                                .on_press(move || store.toggle_context_drawer())
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .min_h(px(32.0))
                                .px_3()
                                .py_1()
                                .rounded(move || theme().radius)
                                .hover(|s| s.bg(move || theme().accent))
                                .focus_visible(|s| {
                                    s.outline(px(2.0)).outline_color(move || theme().ring)
                                })
                                .child(ui_icon(
                                    IconId::PanelRight,
                                    move || store.current_palette(),
                                    move || store.current_icon_mode(),
                                    "foreground",
                                    move || (store.current_icon_size_px() * 0.72).clamp(15.0, 22.0),
                                ))
                                .child(
                                    text(move || {
                                        if store.context_drawer_open.get() {
                                            "Hide Drawer"
                                        } else {
                                            "Show Drawer"
                                        }
                                    })
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().foreground),
                                ),
                        ),
                ),
        )
        // Opt-in Return Dislike ratio bar
        .child(ryd_enabled.then_some(dislike_stats).flatten().map(|stats| {
            let total = (stats.likes + stats.dislikes).max(1);
            let pct = (stats.likes as f32 / total as f32) * 100.0;
            ui_surface()
                .gap_2()
                .child(
                    view().flex_row().items_center().justify_between().child(
                        text(format!(
                            "Community Rating (opt-in): {} likes / {} dislikes ({pct:.1}%)",
                            format_compact_count(stats.likes),
                            format_compact_count(stats.dislikes),
                        ))
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().card_foreground),
                    ),
                )
                .child(ui_progress_bar(move || pct, "Like to dislike ratio"))
        }))
        // Collapsible Description with clickable chapters, timestamps, and hashtags
        .child((!prefs.hide_description).then(|| {
            let expanded = store.description_expanded.get();
            let desc = video.description.clone();
            let chapters = video.chapters.clone();
            let desc_timestamps = extract_timestamps_from_text(&desc);
            let desc_hashtags = extract_hashtags_from_text(&desc);
            let active_ch = ui_state.active_chapter;

            ui_surface()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text("Description")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(ui_button(
                            if expanded { "Show Less" } else { "Expand" },
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || store.description_expanded.update(|v| *v = !*v),
                        )),
                )
                .child(
                    text(if desc.is_empty() {
                        "No video description available.".to_owned()
                    } else {
                        desc
                    })
                    .selectable(true)
                    .number_of_lines(if expanded { 40u32 } else { 3u32 })
                    .text_sm()
                    .text_color(move || theme().muted_foreground),
                )
                // Clickable hashtags extracted from description
                .child((!desc_hashtags.is_empty()).then(|| {
                    let mut row = view().flex_row().flex_wrap().gap_1();
                    for tag in desc_hashtags {
                        let open_tag = tag.clone();
                        row = row.child(ui_button(
                            format!("#{tag}"),
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || store.open_hashtag(open_tag.clone()),
                        ));
                    }
                    row
                }))
                // Clickable chapter buttons with active chapter highlight
                .child((!chapters.is_empty() && !prefs.hide_chapters).then(|| {
                    let mut row = view().flex_row().flex_wrap().gap_1();
                    for (idx, ch) in chapters.into_iter().enumerate() {
                        let start = ch.start_secs as f64;
                        row = row.child(ui_pill_toggle(
                            format!("{} {}", format_duration(ch.start_secs), ch.title),
                            move || {
                                if active_ch.get() == Some(idx) {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || store.seek_to(start),
                        ));
                    }
                    row
                }))
                // Clickable timestamp chips extracted directly from description text when no chapters
                .child(
                    (video.chapters.is_empty() && !desc_timestamps.is_empty()).then(|| {
                        let mut row = view().flex_row().flex_wrap().gap_1();
                        for (label, secs) in desc_timestamps {
                            row = row.child(ui_button(
                                label,
                                ButtonVariant::Secondary,
                                ControlSize::Xs,
                                move || store.seek_to(secs as f64),
                            ));
                        }
                        row
                    }),
                )
        }))
        // Comments section below video (skipped when comments_beside_video docks them in drawer)
        .child(
            (!prefs.hide_comments && !focus_on && !comments_in_drawer).then(|| {
                render_comments_section(
                    store,
                    prefs.hide_comment_likes,
                    prefs.hide_comment_avatars,
                    ui_state,
                )
            }),
        )
}

fn render_comments_section(
    store: AppStore,
    hide_comment_likes: bool,
    hide_comment_avatars: bool,
    ui_state: WatchUiState,
) -> View {
    let query = store.comment_search.get().trim().to_ascii_lowercase();
    let sort_mode = store.comments_sort.get();
    let comments: Vec<Comment> = store
        .comments
        .get()
        .into_iter()
        .filter(|c| {
            query.is_empty()
                || c.text.to_ascii_lowercase().contains(&query)
                || c.author.to_ascii_lowercase().contains(&query)
        })
        .collect();
    let total_count = comments.len();
    let has_more = store.comments_continuation.get().is_some();
    let loading_more = store.comments_loading_more.get();
    let replies_map = store.comment_replies.get();
    let expanded_ids = ui_state.expanded_reply_ids.get();

    let mut list = view().gap_2();
    if comments.is_empty() {
        list = list.child(
            text("No comments loaded for this video yet.")
                .text_xs()
                .text_color(move || theme().muted_foreground),
        );
    } else {
        for c in comments {
            let cid = c.id.clone();
            let like_count = c.like_count;
            let reply_count = c.reply_count;
            let is_expanded = expanded_ids.contains(&cid);
            let loaded_replies = replies_map.get(&cid).cloned();
            let timestamps = extract_timestamps_from_text(&c.text);

            let mut card = view()
                .p_3()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().background)
                .child(render_comment_header(&c, hide_comment_avatars))
                .child(
                    text(c.text)
                        .selectable(true)
                        .text_sm()
                        .text_color(move || theme().foreground),
                );

            if !timestamps.is_empty() {
                let mut chips = view().flex_row().flex_wrap().gap_1();
                for (ts_label, secs) in timestamps {
                    chips = chips.child(ui_button(
                        ts_label,
                        ButtonVariant::Secondary,
                        ControlSize::Xs,
                        move || store.seek_to(secs as f64),
                    ));
                }
                card = card.child(chips);
            }

            let cid_toggle = cid.clone();
            let cid_fetch = cid.clone();
            let has_loaded = loaded_replies.is_some();

            let footer = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child((!hide_comment_likes).then(|| {
                    text(format!("{} likes", format_compact_count(like_count)))
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground)
                }))
                .child((reply_count > 0).then(move || {
                    let lbl = if is_expanded {
                        format!("Hide {reply_count} replies")
                    } else {
                        format!("Show {reply_count} replies")
                    };
                    ui_button(lbl, ButtonVariant::Ghost, ControlSize::Xs, move || {
                        let mut now_open = false;
                        ui_state.expanded_reply_ids.update(|set| {
                            if set.contains(&cid_toggle) {
                                set.remove(&cid_toggle);
                            } else {
                                set.insert(cid_toggle.clone());
                                now_open = true;
                            }
                        });
                        if now_open && !has_loaded {
                            store.load_comment_replies(&cid_fetch, &cid_fetch);
                        }
                    })
                }));

            card = card.child(footer);

            if is_expanded {
                let mut replies_box = view()
                    .ml_4()
                    .pl_3()
                    .gap_2()
                    .border_l_1()
                    .border_color(move || theme().border);
                match loaded_replies {
                    Some(list_replies) if !list_replies.is_empty() => {
                        for rep in list_replies {
                            let rep_likes = rep.like_count;
                            let rep_ts = extract_timestamps_from_text(&rep.text);
                            let mut rep_card = view()
                                .p_2()
                                .gap_1()
                                .rounded_md()
                                .bg(move || theme().card)
                                .child(render_comment_header(&rep, hide_comment_avatars))
                                .child(
                                    text(rep.text)
                                        .selectable(true)
                                        .text_xs()
                                        .text_color(move || theme().card_foreground),
                                );
                            if !rep_ts.is_empty() {
                                let mut rchips = view().flex_row().flex_wrap().gap_1();
                                for (lbl, secs) in rep_ts {
                                    rchips = rchips.child(ui_button(
                                        lbl,
                                        ButtonVariant::Secondary,
                                        ControlSize::Xs,
                                        move || store.seek_to(secs as f64),
                                    ));
                                }
                                rep_card = rep_card.child(rchips);
                            }
                            if !hide_comment_likes {
                                rep_card = rep_card.child(
                                    text(format!("{} likes", format_compact_count(rep_likes)))
                                        .text_xs()
                                        .tabular_nums()
                                        .text_color(move || theme().muted_foreground),
                                );
                            }
                            replies_box = replies_box.child(rep_card);
                        }
                    }
                    Some(_) => {
                        replies_box = replies_box.child(
                            text("No replies returned for this thread.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    }
                    None => {
                        replies_box = replies_box.child(
                            text("Loading replies...")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    }
                }
                card = card.child(replies_box);
            }

            list = list.child(card);
        }
    }

    ui_surface()
        .gap_3()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            text(format!("Comments ({total_count})"))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || theme().card_foreground),
                        )
                        .child(ui_pill_toggle(
                            match sort_mode {
                                CommentsSort::Top => "Sort: Top",
                                CommentsSort::Newest => "Sort: Newest",
                            },
                            move || {
                                if store.comments_sort.get() == CommentsSort::Newest {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || store.toggle_comments_sort(),
                        )),
                )
                .child(
                    ui_input(
                        store.comment_search,
                        "Search comments...".to_owned(),
                        |_| {},
                    )
                    .w(px(210.0)),
                ),
        )
        .child(list)
        .child(has_more.then(move || {
            ui_button(
                if loading_more {
                    "Loading More Comments..."
                } else {
                    "Load More Comments"
                },
                ButtonVariant::Secondary,
                ControlSize::Sm,
                move || store.load_more_comments(),
            )
        }))
}

fn render_comment_header(c: &Comment, hide_comment_avatars: bool) -> View {
    let avatar_el = (!hide_comment_avatars).then(|| match c.author_avatar_url.clone() {
        Some(url) if !url.trim().is_empty() => image(url)
            .w(px(24.0))
            .h(px(24.0))
            .rounded_full()
            .object_fit(ResizeMode::Cover)
            .into_element(),
        _ => {
            let initial = c
                .author
                .trim()
                .trim_start_matches('@')
                .chars()
                .next()
                .map(|ch| ch.to_uppercase().to_string())
                .unwrap_or_else(|| "?".to_owned());
            view()
                .w(px(24.0))
                .h(px(24.0))
                .rounded_full()
                .bg(move || theme().muted)
                .items_center()
                .justify_center()
                .child(
                    text(initial)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        }
    });

    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(avatar_el)
        .child(
            text(c.author.clone())
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(
            text(c.published_label.clone())
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(c.is_pinned.then(|| ui_badge("Pinned", BadgeTone::Primary)))
        .child(
            c.is_hearted
                .then(|| ui_badge("Hearted", BadgeTone::Success)),
        )
}

fn render_context_drawer(
    store: AppStore,
    video: &ecclesia_tube_core::VideoDetails,
    prefs: WatchDrawerPrefs,
    ui_state: WatchUiState,
) -> View {
    let focus_on = store.focus_mode.get();
    let active_tab = store.context_drawer_tab.get();
    let show_comments_tab = prefs.comments_beside_video && !prefs.hide_comments && !focus_on;
    let showing_comments = show_comments_tab && ui_state.drawer_comments_active.get();
    let chapters = video.chapters.clone();
    let related = video.related.clone();
    let active_vid = video.summary.id.clone();

    view()
        .w_full()
        .h_full()
        .bg(move || theme().card)
        .p_3()
        .gap_3()
        // Drawer header: clean full-width tab strip (no duplicate PanelRight toggle)
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(drawer_pill(store, ui_state, "Queue", WatchDrawerTab::Queue))
                .child((!prefs.hide_chapters && prefs.chapters_beside_video).then(|| {
                    drawer_pill(store, ui_state, "Chapters", WatchDrawerTab::Chapters)
                }))
                .child(drawer_pill(
                    store,
                    ui_state,
                    "Transcript",
                    WatchDrawerTab::Transcript,
                ))
                .child((!prefs.hide_live_chat && !focus_on).then(|| {
                    drawer_pill(store, ui_state, "Chat", WatchDrawerTab::LiveChat)
                }))
                .child((!prefs.hide_recommendations && !focus_on).then(|| {
                    drawer_pill(store, ui_state, "Up Next", WatchDrawerTab::UpNext)
                }))
                .child(show_comments_tab.then(|| {
                    ui_pill_toggle(
                        "Comments",
                        move || {
                            if ui_state.drawer_comments_active.get() {
                                PillState::Selected
                            } else {
                                PillState::Inactive
                            }
                        },
                        move || ui_state.drawer_comments_active.set(true),
                    )
                })),
        )
        .child(ui_separator())
        // Active drawer content
        .child(scroll().flex_1().child(if showing_comments {
            render_comments_section(
                store,
                prefs.hide_comment_likes,
                prefs.hide_comment_avatars,
                ui_state,
            )
            .into_element()
        } else {
            match active_tab {
                WatchDrawerTab::Queue => {
                    let items = store.watch_queue.get();
                    let mut col = view().gap_2().child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(ui_pill_toggle(
                                "Shuffle",
                                move || {
                                    if store.queue_shuffle.get() {
                                        PillState::Selected
                                    } else {
                                        PillState::Inactive
                                    }
                                },
                                move || store.set_queue_shuffle(!store.queue_shuffle.get_untracked()),
                            ))
                            .child(ui_pill_toggle(
                                "Loop Queue",
                                move || {
                                    if store.queue_loop.get() {
                                        PillState::Selected
                                    } else {
                                        PillState::Inactive
                                    }
                                },
                                move || store.set_queue_loop(!store.queue_loop.get_untracked()),
                            ))
                            .child(ui_button(
                                "Prev",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || store.play_previous_video(),
                            ))
                            .child(ui_button(
                                "Next",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || store.play_next_in_queue(),
                            )),
                    );

                    if items.is_empty() {
                        col = col.child(
                            text("Watch Queue is empty. Add videos from any card or Up Next.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    } else {
                        for (idx, item) in items.into_iter().enumerate() {
                            let play_v = item.clone();
                            let is_current = item.id == active_vid;
                            col = col.child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(move || {
                                        if is_current {
                                            theme().primary
                                        } else {
                                            theme().border
                                        }
                                    })
                                    .bg(move || {
                                        if is_current {
                                            theme().primary.opacity(0.12)
                                        } else {
                                            theme().background
                                        }
                                    })
                                    .child(
                                        button()
                                            .flex_1()
                                            .on_press(move || store.open_watch(play_v.clone()))
                                            .child(
                                                text(item.title)
                                                    .text_xs()
                                                    .number_of_lines(2u32)
                                                    .text_color(move || theme().card_foreground),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap_1()
                                            .child(ui_button(
                                                "Up",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || store.move_queue_item(idx, true),
                                            ))
                                            .child(ui_button(
                                                "Remove",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || store.remove_from_queue(idx),
                                            )),
                                    ),
                            );
                        }
                    }
                    col.into_element()
                }
                WatchDrawerTab::Chapters => {
                    let active_ch = ui_state.active_chapter;
                    let mut col = view().gap_2();
                    if prefs.hide_chapters || !prefs.chapters_beside_video {
                        col = col.child(
                            text("Chapters side panel is hidden by your Distraction-Free or Layout settings.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    } else if chapters.is_empty() {
                        col = col.child(
                            text("No chapter markers parsed for this video.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    } else {
                        col = col.child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(ui_button(
                                    "Prev Chapter",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || store.jump_to_prev_chapter(),
                                ))
                                .child(ui_button(
                                    "Next Chapter",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || store.jump_to_next_chapter(),
                                )),
                        );
                        for (idx, ch) in chapters.into_iter().enumerate() {
                            let start = ch.start_secs as f64;
                            col = col.child(
                                button()
                                    .on_press(move || store.seek_to(start))
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .w_full()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(move || {
                                        if active_ch.get() == Some(idx) {
                                            theme().primary
                                        } else {
                                            theme().border
                                        }
                                    })
                                    .bg(move || {
                                        if active_ch.get() == Some(idx) {
                                            theme().primary.opacity(0.14)
                                        } else {
                                            AdaptiveColor::TRANSPARENT
                                        }
                                    })
                                    .hover(|s| s.bg(move || theme().accent))
                                    .child(ui_badge(
                                        format_duration(ch.start_secs),
                                        BadgeTone::Primary,
                                    ))
                                    .child(
                                        text(ch.title)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .number_of_lines(1u32)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || theme().card_foreground),
                                    )
                                    .child(when(
                                        move || active_ch.get() == Some(idx),
                                        || ui_badge("Now", BadgeTone::Success),
                                    )),
                            );
                        }
                    }
                    col.into_element()
                }
                WatchDrawerTab::Transcript => {
                    let query = store.transcript_search.get().trim().to_ascii_lowercase();
                    let cues = store.transcript_cues.get();
                    let active_cue = ui_state.active_cue;
                    let notes: Vec<_> = store
                        .study_notes
                        .get()
                        .into_iter()
                        .filter(|n| n.video_id == active_vid)
                        .collect();
                    let editing_id = ui_state.editing_note_id.get();

                    let mut col = view().gap_2().child(ui_input(
                        store.transcript_search,
                        "Search transcript cues...".to_owned(),
                        |_| {},
                    ));
                    if cues.is_empty() {
                        col = col.child(
                            text("No published caption transcript found for this video.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    }
                    for (idx, cue) in cues.into_iter().enumerate() {
                        if !query.is_empty() && !cue.text.to_ascii_lowercase().contains(&query) {
                            continue;
                        }
                        let start = cue.start_secs;
                        col = col.child(
                            button()
                                .on_press(move || store.seek_to(start))
                                .flex_row()
                                .items_start()
                                .gap_2()
                                .w_full()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(move || {
                                    if active_cue.get() == Some(idx) {
                                        theme().primary
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .bg(move || {
                                    if active_cue.get() == Some(idx) {
                                        theme().primary.opacity(0.14)
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .hover(|s| s.bg(move || theme().accent))
                                .child(ui_badge(
                                    format_duration(start as u64),
                                    BadgeTone::Neutral,
                                ))
                                .child(
                                    text(cue.text)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_xs()
                                        .text_color(move || theme().card_foreground),
                                ),
                        );
                    }

                    // Persistent SQLite Study Notes with Add, Snapshot, Edit, Delete, Copy MD, and Export Markdown
                    col = col
                        .child(ui_separator())
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    text("Timestamped Study Notes")
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(ui_button(
                                            "Copy MD",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.copy_all_study_notes_markdown(),
                                        ))
                                        .child(ui_button(
                                            "Export Markdown",
                                            ButtonVariant::Outline,
                                            ControlSize::Xs,
                                            move || store.export_study_notes_markdown(),
                                        )),
                                ),
                        )
                        .child(dynamic(move || {
                            store.notes_export_status.get().map(|status| {
                                text(status)
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground)
                            })
                        }))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(
                                    ui_input(
                                        store.study_note_draft,
                                        "Add note at current timestamp...".to_owned(),
                                        move |_| store.add_study_note(),
                                    )
                                    .flex_1()
                                    .min_w(px(140.0)),
                                )
                                .child(ui_button(
                                    "Save",
                                    ButtonVariant::Primary,
                                    ControlSize::Sm,
                                    move || store.add_study_note(),
                                ))
                                .child(ui_button(
                                    "+ Snapshot Note",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || store.add_study_note_with_snapshot(),
                                )),
                        );

                    for note in notes {
                        let ts = note.timestamp_secs as f64;
                        let nid = note.id.clone();
                        let is_editing = editing_id.as_deref() == Some(nid.as_str());
                        if is_editing {
                            let nid_save = nid.clone();
                            let nid_enter = nid.clone();
                            col = col.child(
                                view()
                                    .p_2()
                                    .gap_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(move || theme().primary)
                                    .bg(move || theme().background)
                                    .child(ui_input(
                                        ui_state.editing_note_draft,
                                        "Edit study note...".to_owned(),
                                        move |val| {
                                            store.update_study_note(&nid_enter, val.to_owned());
                                            ui_state.editing_note_id.set(None);
                                        },
                                    ))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_end()
                                            .gap_1()
                                            .child(ui_button(
                                                "Cancel",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || ui_state.editing_note_id.set(None),
                                            ))
                                            .child(ui_button(
                                                "Save Edit",
                                                ButtonVariant::Primary,
                                                ControlSize::Xs,
                                                move || {
                                                    let next = ui_state
                                                        .editing_note_draft
                                                        .get_untracked();
                                                    store.update_study_note(&nid_save, next);
                                                    ui_state.editing_note_id.set(None);
                                                },
                                            )),
                                    ),
                            );
                        } else {
                            let nid_edit = nid.clone();
                            let body_edit = note.body.clone();
                            let nid_del = nid;
                            col = col.child(
                                view()
                                    .p_2()
                                    .gap_2()
                                    .rounded_md()
                                    .bg(move || theme().secondary)
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_start()
                                            .gap_2()
                                            .child(
                                                button()
                                                    .on_press(move || store.seek_to(ts))
                                                    .child(ui_badge(
                                                        format_duration(note.timestamp_secs),
                                                        BadgeTone::Success,
                                                    )),
                                            )
                                            .child(
                                                text(note.body)
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .selectable(true)
                                                    .text_xs()
                                                    .text_color(move || {
                                                        theme().secondary_foreground
                                                    }),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_end()
                                            .gap_1()
                                            .child(ui_button(
                                                "Edit",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || {
                                                    ui_state
                                                        .editing_note_draft
                                                        .set(body_edit.clone());
                                                    ui_state
                                                        .editing_note_id
                                                        .set(Some(nid_edit.clone()));
                                                },
                                            ))
                                            .child(ui_button(
                                                "Delete",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || store.delete_study_note(&nid_del),
                                            )),
                                    ),
                            );
                        }
                    }
                    col.into_element()
                }
                WatchDrawerTab::LiveChat => {
                    if prefs.hide_live_chat || focus_on {
                        view()
                            .gap_2()
                            .child(
                                text("Live chat is hidden by Focus Mode or Distraction-Free settings.")
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            )
                            .into_element()
                    } else {
                        let msgs = store.live_chat.get();
                    let loading = store.live_chat_loading.get();
                    let has_more = store.live_chat_continuation.get().is_some();
                    let mut col = view().gap_2().child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(ui_pill_toggle(
                                        "Live",
                                        move || {
                                            if store.live_chat_mode.get() == LiveChatMode::Live {
                                                PillState::Selected
                                            } else {
                                                PillState::Inactive
                                            }
                                        },
                                        move || store.refresh_live_chat(LiveChatMode::Live),
                                    ))
                                    .child(ui_pill_toggle(
                                        "VOD Replay",
                                        move || {
                                            if store.live_chat_mode.get() == LiveChatMode::Replay {
                                                PillState::Selected
                                            } else {
                                                PillState::Inactive
                                            }
                                        },
                                        move || store.refresh_live_chat(LiveChatMode::Replay),
                                    )),
                            )
                            .child(ui_button(
                                if loading { "Loading..." } else { "Refresh" },
                                ButtonVariant::Secondary,
                                ControlSize::Xs,
                                move || {
                                    let mode = store.live_chat_mode.get_untracked();
                                    store.refresh_live_chat(mode);
                                },
                            )),
                    );

                    if msgs.is_empty() {
                        col = col.child(
                            text(if loading {
                                "Fetching live chat messages..."
                            } else {
                                "No live chat messages loaded. Press Refresh for active live streams or VOD replays."
                            })
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                        );
                    } else {
                        for msg in msgs {
                            let has_highlight = msg.highlight_badge.is_some();
                            let avatar_el = (!prefs.hide_comment_avatars)
                                .then_some(msg.author_avatar_url.clone())
                                .flatten()
                                .filter(|u| !u.trim().is_empty())
                                .map(|url| {
                                    image(url)
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded_full()
                                        .object_fit(ResizeMode::Cover)
                                });
                            let ts_el = match msg.video_offset_secs {
                                Some(offset) => button()
                                    .on_press(move || store.seek_to(offset as f64))
                                    .child(
                                        text(msg.timestamp_label.clone())
                                            .text_xs()
                                            .tabular_nums()
                                            .text_color(move || theme().primary),
                                    )
                                    .into_element(),
                                None => text(msg.timestamp_label.clone())
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground)
                                    .into_element(),
                            };

                            col = col.child(
                                view()
                                    .p_2()
                                    .gap_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(move || {
                                        if has_highlight {
                                            theme().primary
                                        } else {
                                            theme().border
                                        }
                                    })
                                    .bg(move || theme().background)
                                    .child(
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .child(avatar_el)
                                            .child(
                                                text(msg.author)
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().foreground),
                                            )
                                            .child(
                                                msg.is_owner
                                                    .then(|| ui_badge("Owner", BadgeTone::Primary)),
                                            )
                                            .child(
                                                msg.is_moderator
                                                    .then(|| ui_badge("Mod", BadgeTone::Success)),
                                            )
                                            .child(
                                                msg.is_member.then(|| {
                                                    ui_badge("Member", BadgeTone::Neutral)
                                                }),
                                            )
                                            .child(
                                                msg.highlight_badge
                                                    .map(|b| ui_badge(b, BadgeTone::Warning)),
                                            )
                                            .child(ts_el),
                                    )
                                    .child(
                                        text(msg.text)
                                            .selectable(true)
                                            .text_xs()
                                            .text_color(move || theme().foreground),
                                    ),
                            );
                        }
                    }

                    if has_more {
                        col = col.child(ui_button(
                            if loading {
                                "Loading More Chat..."
                            } else {
                                "Load More Chat"
                            },
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.load_more_live_chat(),
                        ));
                    }
                    col.into_element()
                    }
                }
                WatchDrawerTab::UpNext => {
                    if prefs.hide_recommendations || focus_on {
                        view()
                            .gap_2()
                            .child(
                                text("Related recommendations are hidden by Focus Mode or Distraction-Free settings.")
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            )
                            .into_element()
                    } else {
                        let filtered: Vec<_> = related
                        .into_iter()
                        .filter(|rel| store.should_show_video(rel, FilterSurface::Recommendations))
                        .collect();
                    let mut col = view().gap_2();
                    if filtered.is_empty() {
                        col = col.child(
                            text("No related recommendations shown under current filters.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    } else {
                        for rel in filtered {
                            let play_v = rel.clone();
                            let next_v = rel.clone();
                            let queue_v = rel.clone();
                            col = col.child(
                                view()
                                    .p_2()
                                    .gap_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(move || theme().border)
                                    .child(
                                        button()
                                            .on_press(move || store.open_watch(play_v.clone()))
                                            .child(
                                                text(rel.title)
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .number_of_lines(2u32)
                                                    .text_color(move || theme().card_foreground),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .child((!prefs.hide_uploader_names).then(|| {
                                                text(rel.channel_name)
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .truncate()
                                                    .number_of_lines(1u32)
                                                    .text_xs()
                                                    .text_color(move || theme().muted_foreground)
                                            }))
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(ui_button(
                                                        "Next",
                                                        ButtonVariant::Ghost,
                                                        ControlSize::Xs,
                                                        move || {
                                                            store.play_next_insert(next_v.clone());
                                                        },
                                                    ))
                                                    .child(ui_button(
                                                        "+ Queue",
                                                        ButtonVariant::Ghost,
                                                        ControlSize::Xs,
                                                        move || {
                                                            store.enqueue_video(queue_v.clone());
                                                        },
                                                    )),
                                            ),
                                    ),
                            );
                        }
                    }
                    col.into_element()
                    }
                }
            }
        }))
}

fn drawer_pill(
    store: AppStore,
    ui_state: WatchUiState,
    label: &'static str,
    tab: WatchDrawerTab,
) -> impl IntoElement {
    let is_selected =
        move || !ui_state.drawer_comments_active.get() && store.context_drawer_tab.get() == tab;
    button()
        .selected(is_selected)
        .on_press(move || {
            ui_state.drawer_comments_active.set(false);
            store.context_drawer_tab.set(tab);
        })
        .flex_row()
        .items_center()
        .justify_center()
        .min_h(px(28.0))
        .px_2()
        .py_1()
        .rounded(move || theme().radius)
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
                        theme().secondary_foreground
                    }
                }),
        )
}

const fn quality_label(quality: MediaQuality) -> &'static str {
    match quality {
        MediaQuality::Auto => "Auto",
        MediaQuality::P144 => "144p",
        MediaQuality::P240 => "240p",
        MediaQuality::P360 => "360p",
        MediaQuality::P480 => "480p",
        MediaQuality::P720 => "720p",
        MediaQuality::P1080 => "1080p",
        MediaQuality::P1440 => "1440p",
        MediaQuality::P2160 => "4K",
    }
}

const fn sponsor_category_label(cat: SponsorCategory) -> &'static str {
    match cat {
        SponsorCategory::Sponsor => "Sponsor",
        SponsorCategory::Selfpromo => "Self-Promo",
        SponsorCategory::Interaction => "Interaction",
        SponsorCategory::Intro => "Intro",
        SponsorCategory::Outro => "Outro",
        SponsorCategory::Preview => "Preview",
        SponsorCategory::MusicOfftopic => "Non-Music",
        SponsorCategory::Filler => "Filler",
        SponsorCategory::PoiHighlight => "Highlight",
    }
}

fn build_mirror_url(
    store: AppStore,
    video_id: &ecclesia_tube_core::VideoId,
    at_secs: Option<u64>,
) -> (String, &'static str) {
    let (proto, invidious_url, piped_url) = store.settings.with(|s| {
        (
            s.proxy_instance_protocol,
            s.custom_proxy_instance_url.clone(),
            s.piped_instance_url.clone(),
        )
    });
    let (base, label) = match proto {
        ProxyInstanceProtocol::Piped => (
            piped_url
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| "https://piped.video".to_owned()),
            "Piped Mirror Link",
        ),
        ProxyInstanceProtocol::Invidious => (
            invidious_url
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| "https://yewtu.be".to_owned()),
            "Invidious Mirror Link",
        ),
    };
    let trimmed = base.trim_end_matches('/');
    let url = match at_secs.filter(|&t| t > 0) {
        Some(t) => format!("{trimmed}/watch?v={}&t={t}", video_id.as_str()),
        None => format!("{trimmed}/watch?v={}", video_id.as_str()),
    };
    (url, label)
}

fn format_premiere_countdown(scheduled_unix: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let diff = scheduled_unix.saturating_sub(now);
    if diff <= 0 {
        return "Premiere starting shortly. Press Reload when live.".to_owned();
    }
    let total_mins = diff / 60;
    let days = total_mins / (60 * 24);
    let hours = (total_mins % (60 * 24)) / 60;
    let mins = total_mins % 60;
    if days > 0 {
        format!("Premiere starts in {days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("Premiere starts in {hours}h {mins}m")
    } else {
        format!("Premiere starts in {}m", mins.max(1))
    }
}

/// Downsamples Most-Replayed heatmap buckets into at most `max_bars` normalized `0.0..=1.0` bars.
fn downsample_heatmap(buckets: &[HeatmapBucket], max_bars: usize) -> Vec<f32> {
    if buckets.is_empty() || max_bars == 0 {
        return Vec::new();
    }
    let max_val = buckets
        .iter()
        .map(|b| {
            if b.intensity.is_finite() {
                b.intensity.max(0.0)
            } else {
                0.0
            }
        })
        .fold(0.0_f32, f32::max);
    let denom = if max_val > 0.0 { max_val } else { 1.0 };

    if buckets.len() <= max_bars {
        return buckets
            .iter()
            .map(|b| (b.intensity.max(0.0) / denom).clamp(0.0, 1.0))
            .collect();
    }

    let mut out = Vec::with_capacity(max_bars);
    let total = buckets.len();
    for i in 0..max_bars {
        let start = (i * total) / max_bars;
        let end = (((i + 1) * total) / max_bars).clamp(start + 1, total);
        let peak = buckets[start..end]
            .iter()
            .map(|b| {
                if b.intensity.is_finite() {
                    b.intensity.max(0.0)
                } else {
                    0.0
                }
            })
            .fold(0.0_f32, f32::max);
        out.push((peak / denom).clamp(0.0, 1.0));
    }
    out
}

/// Extracts clickable `M:SS`, `MM:SS`, or `H:MM:SS` timestamp chips from comment or description text.
fn extract_timestamps_from_text(input: &str) -> Vec<(String, u64)> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out: Vec<(String, u64)> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut i = 0;

    while i < len && out.len() < 16 {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b':') {
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b':') {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b':') {
            i += 1;
        }
        if i < len && bytes[i].is_ascii_alphanumeric() {
            continue;
        }
        let token = &input[start..i];
        if let Some(secs) = parse_timestamp_token(token)
            && seen.insert(secs)
        {
            out.push((token.to_owned(), secs));
        }
    }
    out
}

fn parse_timestamp_token(token: &str) -> Option<u64> {
    let parts: Vec<&str> = token.split(':').collect();
    match parts.as_slice() {
        [m_str, s_str] => {
            if s_str.len() != 2 || m_str.is_empty() || m_str.len() > 3 {
                return None;
            }
            let mins: u64 = m_str.parse().ok()?;
            let secs: u64 = s_str.parse().ok()?;
            if secs >= 60 || mins >= 600 {
                return None;
            }
            Some(mins * 60 + secs)
        }
        [h_str, m_str, s_str] => {
            if s_str.len() != 2 || m_str.len() != 2 || h_str.is_empty() || h_str.len() > 2 {
                return None;
            }
            let hours: u64 = h_str.parse().ok()?;
            let mins: u64 = m_str.parse().ok()?;
            let secs: u64 = s_str.parse().ok()?;
            if secs >= 60 || mins >= 60 {
                return None;
            }
            Some(hours * 3600 + mins * 60 + secs)
        }
        _ => None,
    }
}

/// Extracts clickable `#hashtag` slugs from a video description (capped at 8 unique tags).
fn extract_hashtags_from_text(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in input.split_whitespace() {
        let trimmed =
            raw.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | ')' | '(' | '!' | '?'));
        let Some(rest) = trimmed.strip_prefix('#') else {
            continue;
        };
        let tag: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if (2..=32).contains(&tag.len()) && tag.chars().any(char::is_alphabetic) {
            let key = tag.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(tag);
                if out.len() >= 8 {
                    break;
                }
            }
        }
    }
    out
}

/// Individual quick-action enhancement tools eligible for the centered Cinema Modern HUD pill.
/// Intentionally omits the duplicate Settings gear because the Watch HUD already includes a
/// dedicated Settings gear in its right cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CenterToolId {
    LoopVideo,
    StopPlayback,
    VolumeBooster,
    FocusMode,
    CinemaMode,
    TheaterMode,
    PopoutPip,
    SpeedDecrease,
    SpeedIndicator,
    SpeedIncrease,
    VideoFilters,
    FlipHorizontal,
    FlipVertical,
    RotateVideo,
    Screenshot,
    Shortcuts,
    StatsOverlay,
    AbLoop,
    SponsorBlock,
    ExternalPlayer,
}

/// 3-tier responsive layout decision for the center enhancement pill inside the Watch HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CenterToolsLayout {
    /// Every enabled tool fits inline inside the frosted center pill.
    AllInline,
    /// Leading tools stay inline while remaining tools fold into a `+N` floating popover.
    Partial { inline_count: usize },
    /// Very narrow viewport collapses into a compact `Tools (N)` pill opening the popover grid.
    CompactDrawer,
}

fn enabled_center_tools(controls: EnhancementBarControls) -> Vec<CenterToolId> {
    let mut list = Vec::with_capacity(16);
    if controls.loop_video {
        list.push(CenterToolId::LoopVideo);
    }
    if controls.stop_playback {
        list.push(CenterToolId::StopPlayback);
    }
    if controls.volume_booster {
        list.push(CenterToolId::VolumeBooster);
    }
    if controls.focus_mode {
        list.push(CenterToolId::FocusMode);
    }
    if controls.cinema_mode {
        list.push(CenterToolId::CinemaMode);
    }
    if controls.theater_mode {
        list.push(CenterToolId::TheaterMode);
    }
    if controls.popout_pip {
        list.push(CenterToolId::PopoutPip);
    }
    if controls.speed_decrease {
        list.push(CenterToolId::SpeedDecrease);
    }
    if controls.speed_indicator {
        list.push(CenterToolId::SpeedIndicator);
    }
    if controls.speed_increase {
        list.push(CenterToolId::SpeedIncrease);
    }
    if controls.video_filters {
        list.push(CenterToolId::VideoFilters);
    }
    if controls.flip_horizontal {
        list.push(CenterToolId::FlipHorizontal);
    }
    if controls.flip_vertical {
        list.push(CenterToolId::FlipVertical);
    }
    if controls.rotate_video {
        list.push(CenterToolId::RotateVideo);
    }
    if controls.screenshot {
        list.push(CenterToolId::Screenshot);
    }
    if controls.shortcuts {
        list.push(CenterToolId::Shortcuts);
    }
    if controls.stats_overlay {
        list.push(CenterToolId::StatsOverlay);
    }
    if controls.ab_loop {
        list.push(CenterToolId::AbLoop);
    }
    if controls.sponsorblock {
        list.push(CenterToolId::SponsorBlock);
    }
    if controls.external_player {
        list.push(CenterToolId::ExternalPlayer);
    }
    list
}

fn estimate_hud_side_widths(stage_w: f32, hud_icon_px: f32) -> (f32, f32) {
    let btn_w = (hud_icon_px + 8.0).max(32.0);
    let left_px = btn_w * 4.0
        + if stage_w >= 680.0 { 76.0 } else { 0.0 }
        + if stage_w >= 540.0 { 82.0 } else { 0.0 }
        + if stage_w >= 980.0 { 166.0 } else { 0.0 };
    let right_px = btn_w * 7.0 + 36.0;
    (left_px, right_px)
}

fn compute_center_tools_layout(
    total: usize,
    stage_w: f32,
    left_px: f32,
    right_px: f32,
    pill_icon_px: f32,
) -> CenterToolsLayout {
    if total == 0 {
        return CenterToolsLayout::AllInline;
    }
    let hud_margins_px = 36.0;
    let center_budget = (stage_w - left_px - right_px - hud_margins_px).max(0.0);
    let slot_px = (pill_icon_px + 6.0).max(28.0) + 2.0;
    let close_chrome_px = 46.0;
    let more_chrome_px = 44.0;

    if (total as f32) * slot_px + close_chrome_px <= center_budget {
        return CenterToolsLayout::AllInline;
    }
    let avail_for_inline = center_budget - close_chrome_px - more_chrome_px;
    if avail_for_inline >= slot_px * 2.0 {
        let inline_count = ((avail_for_inline / slot_px).floor() as usize).clamp(2, total - 1);
        CenterToolsLayout::Partial { inline_count }
    } else {
        CenterToolsLayout::CompactDrawer
    }
}

fn append_center_tool(
    row: View,
    store: AppStore,
    tool: CenterToolId,
    glyph_px_fn: impl Fn() -> f32 + Copy + 'static,
) -> View {
    let palette_fn = move || store.current_palette();
    let ext_preset = move || store.settings.with(|s| s.player.external_player);

    match tool {
        CenterToolId::LoopVideo => row.child(ui_pill_hud_icon_button(
            IconId::RepeatOne,
            move || {
                if store.watch_looping.get() {
                    SharedString::from("Loop Video (On)")
                } else {
                    SharedString::from("Loop Video")
                }
            },
            glyph_px_fn,
            move || store.watch_looping.get(),
            palette_fn,
            move || store.toggle_loop_video(),
        )),
        CenterToolId::StopPlayback => row.child(ui_pill_hud_icon_button(
            IconId::StopSquare,
            move || store.tr("controls.icon.stop_playback"),
            glyph_px_fn,
            || false,
            palette_fn,
            move || store.stop_playback(),
        )),
        CenterToolId::VolumeBooster => row.child(ui_pill_hud_icon_button(
            IconId::VolumeBoost,
            move || {
                let (on, gain) = store.settings.with(|s| {
                    (
                        s.player.enhancements.audio.boost_enabled,
                        s.player.enhancements.audio.volume_boost,
                    )
                });
                if on && gain > 1.01 {
                    SharedString::from(format!("Audio Booster ({gain:.1}x)"))
                } else {
                    SharedString::from("Audio Booster (1.0x)")
                }
            },
            glyph_px_fn,
            move || {
                store.active_enhancement_popover.get() == EnhancementPopover::AudioBoost
                    || store.settings.with(|s| {
                        s.player.enhancements.audio.boost_enabled
                            && s.player.enhancements.audio.volume_boost > 1.01
                    })
            },
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::AudioBoost),
        )),
        CenterToolId::FocusMode => row.child(ui_pill_hud_icon_button(
            IconId::FocusScreen,
            move || {
                if store.focus_mode.get() {
                    SharedString::from("Focus Mode (On)")
                } else {
                    SharedString::from("Distraction-Free Focus Mode")
                }
            },
            glyph_px_fn,
            move || store.focus_mode.get(),
            palette_fn,
            move || store.toggle_focus_mode(),
        )),
        CenterToolId::CinemaMode => row.child(ui_pill_hud_icon_button(
            IconId::CinemaDim,
            move || {
                let (on, opacity) = store.settings.with(|s| {
                    (
                        s.player.enhancements.cinema.enabled,
                        s.player.enhancements.cinema.backdrop_opacity,
                    )
                });
                if on {
                    SharedString::from(format!("Cinema Dimming ({:.0}%)", opacity * 100.0))
                } else {
                    SharedString::from("Cinema Dimming")
                }
            },
            glyph_px_fn,
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.cinema.enabled)
            },
            palette_fn,
            move || store.toggle_cinema_dimming(),
        )),
        CenterToolId::TheaterMode => row.child(ui_pill_hud_icon_button(
            IconId::ExpandPlayer,
            move || store.tr("player.theater_mode"),
            glyph_px_fn,
            move || matches!(store.viewing_mode.get(), ViewingMode::Theatre),
            palette_fn,
            move || {
                if store.is_fullscreen_untracked() {
                    store.exit_fullscreen();
                }
                store.viewing_mode.update(|m| {
                    *m = match *m {
                        ViewingMode::Theatre => ViewingMode::Standard,
                        _ => ViewingMode::Theatre,
                    };
                });
            },
        )),
        CenterToolId::PopoutPip => row.child(ui_pill_hud_icon_button(
            IconId::PictureInPicture,
            "Pop-up Picture-in-Picture",
            glyph_px_fn,
            move || store.pip_window_open.get(),
            palette_fn,
            move || store.pip_window_open.update(|v| *v = !*v),
        )),
        CenterToolId::SpeedDecrease => row.child(ui_pill_hud_icon_button(
            IconId::SpeedDown,
            "Decrease Speed (-0.05x)",
            glyph_px_fn,
            || false,
            palette_fn,
            move || store.adjust_speed_fine(-1),
        )),
        CenterToolId::SpeedIndicator => row.child(ui_pill_hud_icon_button(
            IconId::Speed,
            move || {
                SharedString::from(format!(
                    "Playback Speed ({:.2}x)",
                    store.playback.with(|p| p.playback_rate)
                ))
            },
            glyph_px_fn,
            move || {
                store.active_enhancement_popover.get() == EnhancementPopover::SpeedControl
                    || (store.playback.with(|p| p.playback_rate) - 1.0).abs() > 0.01
            },
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::SpeedControl),
        )),
        CenterToolId::SpeedIncrease => row.child(ui_pill_hud_icon_button(
            IconId::SpeedUp,
            "Increase Speed (+0.05x)",
            glyph_px_fn,
            || false,
            palette_fn,
            move || store.adjust_speed_fine(1),
        )),
        CenterToolId::VideoFilters => row.child(ui_pill_hud_icon_button(
            IconId::VideoFilters,
            move || {
                let (on, preset) = store.settings.with(|s| {
                    (
                        s.player.enhancements.filters.enabled,
                        s.player.enhancements.filters.preset,
                    )
                });
                if on && preset != VideoFilterPreset::Normal {
                    SharedString::from(format!("Video Filters ({})", filter_short_name(preset)))
                } else {
                    SharedString::from("Video Filters")
                }
            },
            glyph_px_fn,
            move || {
                store.active_enhancement_popover.get() == EnhancementPopover::VideoFilters
                    || store
                        .settings
                        .with(|s| s.player.enhancements.filters.enabled)
            },
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::VideoFilters),
        )),
        CenterToolId::FlipHorizontal => row.child(ui_pill_hud_icon_button(
            IconId::FlipHorizontal,
            "Flip Horizontal",
            glyph_px_fn,
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.transform.flip_horizontal)
            },
            palette_fn,
            move || store.flip_video_horizontal(),
        )),
        CenterToolId::FlipVertical => row.child(ui_pill_hud_icon_button(
            IconId::FlipVertical,
            "Flip Vertical",
            glyph_px_fn,
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.transform.flip_vertical)
            },
            palette_fn,
            move || store.flip_video_vertical(),
        )),
        CenterToolId::RotateVideo => row.child(ui_pill_hud_icon_button(
            IconId::RotateCw,
            move || {
                let deg = store
                    .settings
                    .with(|s| s.player.enhancements.transform.rotation.degrees());
                if deg == 0 {
                    SharedString::from("Rotate 90 deg")
                } else {
                    SharedString::from(format!("Rotate 90 deg ({deg} deg)"))
                }
            },
            glyph_px_fn,
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.transform.rotation != VideoRotation::Deg0)
            },
            palette_fn,
            move || store.rotate_video_90(),
        )),
        CenterToolId::Screenshot => row.child(ui_pill_hud_icon_button(
            IconId::Screenshot,
            "Capture Screenshot",
            glyph_px_fn,
            || false,
            palette_fn,
            move || store.capture_screenshot(),
        )),
        CenterToolId::Shortcuts => row.child(ui_pill_hud_icon_button(
            IconId::Keyboard,
            "Keyboard Shortcuts (Shift+?)",
            glyph_px_fn,
            move || store.shortcuts_modal_open.get(),
            palette_fn,
            move || store.shortcuts_modal_open.update(|v| *v = !*v),
        )),
        CenterToolId::StatsOverlay => row.child(ui_pill_hud_icon_button(
            IconId::CodeBrackets,
            "Stats for Nerds",
            glyph_px_fn,
            move || store.stats_for_nerds.get(),
            palette_fn,
            move || store.toggle_stats_for_nerds(),
        )),
        CenterToolId::AbLoop => row.child(ui_pill_hud_icon_button(
            IconId::Loop,
            "A-B Loop",
            glyph_px_fn,
            move || {
                store.playback.with(|p| p.ab_loop.is_some())
                    || store.active_enhancement_popover.get() == EnhancementPopover::AbLoopControls
            },
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::AbLoopControls),
        )),
        CenterToolId::SponsorBlock => row.child(ui_pill_hud_icon_button(
            IconId::Shield,
            "SponsorBlock",
            glyph_px_fn,
            move || store.active_enhancement_popover.get() == EnhancementPopover::SponsorSubmit,
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::SponsorSubmit),
        )),
        CenterToolId::ExternalPlayer => row.child(ui_pill_hud_icon_button(
            IconId::ExternalLink,
            move || {
                SharedString::from(format!(
                    "Open in External Player ({})",
                    preset_display_name(ext_preset())
                ))
            },
            glyph_px_fn,
            || false,
            palette_fn,
            move || {
                let preset = store.settings.with_untracked(|s| s.player.external_player);
                store.launch_active_in_external_player(preset);
            },
        )),
    }
}

/// Razor-thin `3 px` hairline progress bar shown along the bottom edge of the video stage while
/// taskbar-style HUD Auto-Hide has tucked the main HUD bar out of sight.
fn render_autohide_hairline_bar(store: AppStore) -> View {
    let dur_memo = computed(move || store.playback_duration_secs.get().unwrap_or(740.0).max(1.0));
    view()
        .w_full()
        .h(px(3.0))
        .relative()
        .overflow_hidden()
        .bg(move || {
            theme()
                .color("progress-track")
                .unwrap_or_else(|| theme().muted)
                .opacity(0.45)
        })
        .child(
            view()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .style_with(move |s| {
                    let buf = store.playback_buffered_secs.get();
                    let dur = dur_memo.get();
                    let pct = (buf / dur).clamp(0.0, 1.0) as f32;
                    s.w(relative(pct)).bg(move || {
                        theme()
                            .color("progress-buffered")
                            .unwrap_or_else(|| theme().muted_foreground)
                            .opacity(0.55)
                    })
                }),
        )
        .child(
            view()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .style_with(move |s| {
                    let pos = store.playback_pos_secs.get();
                    let dur = dur_memo.get();
                    let pct = (pos / dur).clamp(0.0, 1.0) as f32;
                    s.w(relative(pct)).bg(move || {
                        theme()
                            .color("progress-watched")
                            .unwrap_or_else(|| theme().primary)
                    })
                }),
        )
}

/// Floating frosted popover positioned directly above the center of the Watch HUD displaying
/// overflow (`+N`) or narrow-viewport (`Tools (N)`) enhancement tools without growing HUD height.
fn render_center_overflow_popover(store: AppStore, ui_state: WatchUiState) -> View {
    let palette_fn = move || store.current_palette();
    let hud_icon_px = move || (store.current_icon_size_px() * 1.08).clamp(25.0, 36.0);
    let pill_icon_px = move || (store.current_icon_size_px() * 0.90).clamp(21.0, 30.0);

    view()
        .absolute()
        .bottom(px(70.0))
        .left_0()
        .right_0()
        .items_center()
        .child(
            view()
                .max_w(px(360.0))
                .px_3()
                .py_2()
                .gap_2()
                .rounded_xl()
                .bg(move || {
                    theme()
                        .color("hud-scrim")
                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                        .opacity(0.95)
                })
                .border_1()
                .border_color(move || {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().primary_foreground)
                        .opacity(0.16)
                })
                .on_mouse_enter(move |_: &MouseEvent| ui_state.hud_bottom_hovered.set(true))
                .on_mouse_leave(move |_: &MouseEvent| ui_state.hud_bottom_hovered.set(false))
                .child(dynamic(move || {
                    let controls = store
                        .settings
                        .with(|s| s.player.enhancements.visible_controls);
                    let tools = enabled_center_tools(controls);
                    let stage_w = ui_state.measured_stage_w.get();
                    let h_px = hud_icon_px();
                    let p_px = pill_icon_px();
                    let (left_px, right_px) = estimate_hud_side_widths(stage_w, h_px);

                    let items: Vec<CenterToolId> = match compute_center_tools_layout(
                        tools.len(),
                        stage_w,
                        left_px,
                        right_px,
                        p_px,
                    ) {
                        CenterToolsLayout::AllInline => Vec::new(),
                        CenterToolsLayout::Partial { inline_count } => {
                            tools.into_iter().skip(inline_count).collect()
                        }
                        CenterToolsLayout::CompactDrawer => tools,
                    };

                    let header_title = if items.is_empty() {
                        SharedString::from("Enhancement Tools")
                    } else {
                        SharedString::from(format!("Enhancement Tools ({})", items.len()))
                    };

                    let mut grid = view().flex_row().flex_wrap().items_center().gap_1();
                    for tool in items {
                        grid = append_center_tool(grid, store, tool, pill_icon_px);
                    }

                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    text(header_title)
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                        }),
                                )
                                .child(
                                    button()
                                        .accessibility_label("Close tools popover")
                                        .on_press(move || ui_state.center_overflow_open.set(false))
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded_full()
                                        .items_center()
                                        .justify_center()
                                        .bg(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.14)
                                        })
                                        .transition_colors()
                                        .duration(MOTION_INSTANT_MS)
                                        .hover(|s| s.bg(move || theme().destructive))
                                        .child(icon_svg(
                                            IconId::CloseSmall,
                                            palette_fn,
                                            "hud-foreground",
                                            13.0,
                                        )),
                                ),
                        )
                        .child(grid)
                })),
        )
}

/// Sleek 3-zone dark bottom HUD overlay for `UiLayoutStyle::CinemaModern`, featuring the
/// segmented chapter scrub bar, fixed-height single-row transport + centered frosted enhancement
/// pill (with circular red-hover close button & 3-tier responsive `+N` overflow), single
/// Settings gear, and a far-right Windows-taskbar-style Auto-Hide / Pin HUD toggle.
fn render_cinema_modern_hud(
    store: AppStore,
    is_fullscreen_stage: bool,
    ui_state: WatchUiState,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let hud_icon_px = move || (store.current_icon_size_px() * 1.08).clamp(25.0, 36.0);
    let play_icon_px = move || (store.current_icon_size_px() * 1.06).clamp(25.0, 36.0);
    let pill_icon_px = move || (store.current_icon_size_px() * 0.90).clamp(21.0, 30.0);
    let dur_memo = computed(move || store.playback_duration_secs.get().unwrap_or(740.0).max(1.0));
    let clock_memo = computed(move || {
        (
            store.playback_pos_secs.get().max(0.0) as u64,
            store.playback_duration_secs.get().unwrap_or(0.0).max(0.0) as u64,
        )
    });
    let ab_memo = computed(move || store.playback.with(|p| p.ab_loop));
    let playing_memo = computed(move || {
        store
            .playback
            .with(|p| matches!(p.state, PlaybackState::Playing))
    });
    let muted_memo = computed(move || store.playback.with(|p| matches!(p.mute, MuteMode::Muted)));
    let hud_auto_hide_memo =
        computed(move || store.settings.with(|s| s.player.enhancements.hud_auto_hide));
    let inside_controls = computed(move || {
        store.settings.with(|s| {
            (
                s.player.enhancements.show_enhancement_bar
                    && s.player.enhancements.control_bar_placement
                        == ControlBarPlacement::InsidePlayer,
                s.player.enhancements.visible_controls,
            )
        })
    });

    view()
        .w_full()
        .px_3()
        .pt(px(2.0))
        .pb(px(3.0))
        .gap(px(2.0))
        .bg(move || {
            theme()
                .color("hud-scrim")
                .unwrap_or_else(|| AdaptiveColor::from(black()))
                .opacity(0.90)
        })
        .child(render_instant_seekbar(store, dur_memo, ab_memo))
        .child(
            view()
                .w_full()
                .h(move || Length::from(px((hud_icon_px() + 8.0).max(34.0))))
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                // Zone 1: Left transport cluster + responsive volume slider, clock & chapter chip
                .child(
                    view()
                        .h_full()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .child(
                            button()
                                .accessibility_label("Play or pause")
                                .on_press(move || store.toggle_play_pause())
                                .w(move || Length::from(px((play_icon_px() + 8.0).max(32.0))))
                                .h(move || Length::from(px((play_icon_px() + 6.0).max(32.0))))
                                .rounded_md()
                                .items_center()
                                .justify_center()
                                .hover(|s| {
                                    s.bg(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                            .opacity(0.18)
                                    })
                                })
                                .child(dynamic(move || {
                                    ui_icon(
                                        if playing_memo.get() {
                                            IconId::Pause
                                        } else {
                                            IconId::Play
                                        },
                                        palette_fn,
                                        || ecclesia_tube_core::IconColorMode::Monochrome,
                                        "hud-foreground",
                                        play_icon_px,
                                    )
                                })),
                        )
                        .child(ui_scaled_hud_icon_button(
                            IconId::SkipBack,
                            "Seek backward 10 seconds",
                            hud_icon_px,
                            || false,
                            palette_fn,
                            move || store.seek_by(-10.0),
                        ))
                        .child(ui_scaled_hud_icon_button(
                            IconId::SkipForward,
                            "Play next video in queue",
                            hud_icon_px,
                            || false,
                            palette_fn,
                            move || store.play_next_in_queue(),
                        ))
                        .child(
                            button()
                                .accessibility_label("Toggle mute")
                                .on_press(move || store.toggle_mute())
                                .w(move || Length::from(px((hud_icon_px() + 8.0).max(32.0))))
                                .h(move || Length::from(px((hud_icon_px() + 6.0).max(32.0))))
                                .rounded_md()
                                .items_center()
                                .justify_center()
                                .hover(|s| {
                                    s.bg(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                            .opacity(0.18)
                                    })
                                })
                                .child(dynamic(move || {
                                    ui_icon(
                                        if muted_memo.get() {
                                            IconId::VolumeMute
                                        } else {
                                            IconId::VolumeHigh
                                        },
                                        palette_fn,
                                        || ecclesia_tube_core::IconColorMode::Monochrome,
                                        "hud-foreground",
                                        hud_icon_px,
                                    )
                                })),
                        )
                        .child(when(
                            move || ui_state.measured_stage_w.get() >= 680.0,
                            move || {
                                view().w(px(68.0)).child(ui_slider(
                                    move || f64::from(store.playback.with(|p| p.volume)),
                                    0.0,
                                    1.0,
                                    0.05,
                                    "Volume",
                                    move |v| store.set_volume(v as f32),
                                ))
                            },
                        ))
                        .child(when(
                            move || ui_state.measured_stage_w.get() >= 540.0,
                            move || {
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
                                .ml_1()
                                .text_color(move || {
                                    theme()
                                        .color("hud-foreground")
                                        .unwrap_or_else(|| theme().primary_foreground)
                                })
                            },
                        ))
                        // Clickable active chapter indicator (`<Chapter> >`) when width allows
                        .child(dynamic(move || {
                            if ui_state.measured_stage_w.get() < 980.0 {
                                return None;
                            }
                            let active_idx = ui_state.active_chapter.get();
                            let title = store.watch_video.with(|opt| {
                                let v = opt.as_ref()?;
                                let idx = active_idx.unwrap_or(0);
                                v.chapters.get(idx).map(|c| c.title.clone())
                            })?;
                            Some(
                                button()
                                    .accessibility_label("Open chapters panel")
                                    .on_press(move || {
                                        store.context_drawer_open.set(true);
                                        ui_state.in_video_card_open.set(true);
                                        ui_state.in_video_tab.set(ModernInVideoTab::Chapters);
                                        store.context_drawer_tab.set(WatchDrawerTab::Chapters);
                                    })
                                    .ml_1()
                                    .px_2()
                                    .py(px(2.0))
                                    .max_w(px(160.0))
                                    .rounded_sm()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .hover(|s| {
                                        s.bg(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.16)
                                        })
                                    })
                                    .child(
                                        text(title)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .number_of_lines(1u32)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                theme()
                                                    .color("hud-foreground")
                                                    .unwrap_or_else(|| theme().primary_foreground)
                                            }),
                                    )
                                    .child(icon_svg(
                                        IconId::ChevronRight,
                                        palette_fn,
                                        "hud-foreground",
                                        13.0,
                                    )),
                            )
                        }))
                        // Inline A-B chip when loop is active
                        .child(dynamic(move || {
                            ab_memo.get().map(|ab| {
                                let rep_suffix = store
                                    .watch_ab_repeats
                                    .get()
                                    .map(|n| format!(" ({n}x)"))
                                    .unwrap_or_default();
                                button()
                                    .accessibility_label("Open A-B Loop controls")
                                    .on_press(move || {
                                        toggle_popover(store, EnhancementPopover::AbLoopControls);
                                    })
                                    .ml_1()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(move || {
                                        theme().color("info").unwrap_or_else(|| theme().ring)
                                    })
                                    .bg(move || {
                                        theme()
                                            .color("info")
                                            .unwrap_or_else(|| theme().ring)
                                            .opacity(0.22)
                                    })
                                    .child(
                                        text(format!(
                                            "A {} - B {}{}",
                                            format_duration(ab.start.as_secs()),
                                            format_duration(ab.end.as_secs()),
                                            rep_suffix,
                                        ))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .tabular_nums()
                                        .text_color(
                                            move || {
                                                theme()
                                                    .color("hud-foreground")
                                                    .unwrap_or_else(|| theme().primary_foreground)
                                            },
                                        ),
                                    )
                            })
                        })),
                )
                // Zone 2: Center frosted Enhancement Pill (fixed height, circular red-hover X, 3-tier +N overflow)
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .child(dynamic(move || {
                            let (show_inside, controls) = inside_controls.get();
                            if !show_inside {
                                return None;
                            }
                            let tools = enabled_center_tools(controls);
                            if tools.is_empty() {
                                return None;
                            }

                            let h_px = hud_icon_px();
                            let p_px = pill_icon_px();
                            let row_h = (h_px + 8.0).max(34.0);
                            let pill_h = (row_h - 2.0).max(30.0);
                            let close_sz = (pill_h - 6.0).max(24.0);

                            if !ui_state.center_tools_expanded.get() {
                                return Some(
                                    view()
                                        .h(px(pill_h))
                                        .px(px(3.0))
                                        .rounded_full()
                                        .flex_row()
                                        .items_center()
                                        .bg(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.11)
                                        })
                                        .border_1()
                                        .border_color(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.16)
                                        })
                                        .child(
                                            button()
                                                .accessibility_label("Show enhancement controls")
                                                .on_press(move || {
                                                    ui_state.center_tools_expanded.set(true);
                                                })
                                                .h(px(close_sz))
                                                .px(px(8.0))
                                                .rounded_full()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(5.0))
                                                .hover(|s| {
                                                    s.bg(move || {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.16)
                                                    })
                                                })
                                                .child(icon_svg(
                                                    IconId::Sliders,
                                                    palette_fn,
                                                    "hud-foreground",
                                                    17.0,
                                                ))
                                                .child(
                                                    text("Tools")
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(move || {
                                                            theme()
                                                                .color("hud-foreground")
                                                                .unwrap_or_else(|| {
                                                                    theme().primary_foreground
                                                                })
                                                        }),
                                                ),
                                        ),
                                );
                            }

                            let stage_w = ui_state.measured_stage_w.get();
                            let (left_px, right_px) = estimate_hud_side_widths(stage_w, h_px);

                            let layout = compute_center_tools_layout(
                                tools.len(),
                                stage_w,
                                left_px,
                                right_px,
                                p_px,
                            );

                            let make_close_btn = move || {
                                button()
                                    .accessibility_label("Hide enhancement controls")
                                    .on_press(move || {
                                        ui_state.center_tools_expanded.set(false);
                                        ui_state.center_overflow_open.set(false);
                                    })
                                    .w(px(close_sz))
                                    .h(px(close_sz))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .bg(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                            .opacity(0.15)
                                    })
                                    .transition_colors()
                                    .duration(MOTION_INSTANT_MS)
                                    .hover(|s| s.bg(move || theme().destructive))
                                    .child(icon_svg(
                                        IconId::CloseSmall,
                                        palette_fn,
                                        "hud-foreground",
                                        15.0,
                                    ))
                            };

                            match layout {
                                CenterToolsLayout::CompactDrawer => {
                                    let count = tools.len();
                                    let is_open = ui_state.center_overflow_open.get();
                                    Some(
                                        view()
                                            .h(px(pill_h))
                                            .px(px(3.0))
                                            .rounded_full()
                                            .flex_row()
                                            .items_center()
                                            .bg(move || {
                                                theme()
                                                    .color("hud-foreground")
                                                    .unwrap_or_else(|| theme().primary_foreground)
                                                    .opacity(0.11)
                                            })
                                            .border_1()
                                            .border_color(move || {
                                                theme()
                                                    .color("hud-foreground")
                                                    .unwrap_or_else(|| theme().primary_foreground)
                                                    .opacity(0.16)
                                            })
                                            .child(
                                                button()
                                                    .accessibility_label(
                                                        "Toggle enhancement tools drawer",
                                                    )
                                                    .on_press(move || {
                                                        ui_state
                                                            .center_overflow_open
                                                            .update(|v| *v = !*v);
                                                    })
                                                    .h(px(close_sz))
                                                    .px(px(8.0))
                                                    .rounded_full()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .bg(move || {
                                                        if is_open {
                                                            theme().primary
                                                        } else {
                                                            AdaptiveColor::TRANSPARENT
                                                        }
                                                    })
                                                    .hover(move |s| {
                                                        s.bg(move || {
                                                            if is_open {
                                                                theme().primary.opacity(0.9)
                                                            } else {
                                                                theme()
                                                                    .color("hud-foreground")
                                                                    .unwrap_or_else(|| {
                                                                        theme().primary_foreground
                                                                    })
                                                                    .opacity(0.16)
                                                            }
                                                        })
                                                    })
                                                    .child(icon_svg(
                                                        IconId::Sliders,
                                                        palette_fn,
                                                        "hud-foreground",
                                                        17.0,
                                                    ))
                                                    .child(
                                                        text(format!("Tools ({count})"))
                                                            .text_xs()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .tabular_nums()
                                                            .text_color(move || {
                                                                theme()
                                                                    .color("hud-foreground")
                                                                    .unwrap_or_else(|| {
                                                                        theme().primary_foreground
                                                                    })
                                                            }),
                                                    ),
                                            ),
                                    )
                                }
                                CenterToolsLayout::AllInline => {
                                    let mut pill = view()
                                        .h(px(pill_h))
                                        .pl(px(6.0))
                                        .pr(px(3.0))
                                        .rounded_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(2.0))
                                        .bg(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.11)
                                        })
                                        .border_1()
                                        .border_color(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.16)
                                        });
                                    for tool in tools {
                                        pill = append_center_tool(pill, store, tool, pill_icon_px);
                                    }
                                    pill = pill
                                        .child(view().w(px(1.0)).h(px(16.0)).mx_1().bg(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.22)
                                        }))
                                        .child(make_close_btn());
                                    Some(pill)
                                }
                                CenterToolsLayout::Partial { inline_count } => {
                                    let overflow_count = tools.len().saturating_sub(inline_count);
                                    let is_open = ui_state.center_overflow_open.get();
                                    let mut pill = view()
                                        .h(px(pill_h))
                                        .pl(px(6.0))
                                        .pr(px(3.0))
                                        .rounded_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(2.0))
                                        .bg(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.11)
                                        })
                                        .border_1()
                                        .border_color(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.16)
                                        });
                                    for tool in tools.into_iter().take(inline_count) {
                                        pill = append_center_tool(pill, store, tool, pill_icon_px);
                                    }
                                    pill = pill
                                        .child(
                                            button()
                                                .accessibility_label(format!(
                                                    "Show {overflow_count} more enhancement tools"
                                                ))
                                                .on_press(move || {
                                                    ui_state
                                                        .center_overflow_open
                                                        .update(|v| *v = !*v);
                                                })
                                                .h(px(close_sz))
                                                .px(px(7.0))
                                                .rounded_full()
                                                .items_center()
                                                .justify_center()
                                                .bg(move || {
                                                    if is_open {
                                                        theme().primary
                                                    } else {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| {
                                                                theme().primary_foreground
                                                            })
                                                            .opacity(0.15)
                                                    }
                                                })
                                                .hover(move |s| s.bg(move || theme().primary))
                                                .child(
                                                    text(format!("+{overflow_count}"))
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .tabular_nums()
                                                        .text_color(move || {
                                                            theme()
                                                                .color("hud-foreground")
                                                                .unwrap_or_else(|| {
                                                                    theme().primary_foreground
                                                                })
                                                        }),
                                                ),
                                        )
                                        .child(view().w(px(1.0)).h(px(16.0)).mx_1().bg(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().primary_foreground)
                                                .opacity(0.22)
                                        }))
                                        .child(make_close_btn());
                                    Some(pill)
                                }
                            }
                        })),
                )
                // Zone 3: Right HUD cluster (Highlight + Autoplay + CC + Single Gear + Mini + Theater + Fullscreen + Auto-Hide Pin)
                .child(
                    view()
                        .h_full()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .child(dynamic(move || {
                            store.sponsor_highlight_secs.get().map(|ts| {
                                ui_hud_chip(
                                    format!("Highlight {}", format_duration(ts.max(0.0) as u64)),
                                    || false,
                                    move || store.jump_to_sponsor_highlight(),
                                )
                            })
                        }))
                        .child(ui_borderless_icon_tooltip_button_scaled(
                            IconId::Repeat,
                            move || store.tr("player.settings.autoplay"),
                            hud_icon_px,
                            move || store.settings.with(|s| s.player.autoplay_queue),
                            true,
                            palette_fn,
                            move || {
                                let next =
                                    !store.settings.with_untracked(|s| s.player.autoplay_queue);
                                store.update_settings(|s| s.player.autoplay_queue = next);
                            },
                        ))
                        .child(ui_borderless_icon_tooltip_button_scaled(
                            IconId::Captions,
                            move || {
                                if !store.captions_enabled.get() {
                                    SharedString::from("Subtitles / Captions (C)")
                                } else if let Some(lang) = store.active_caption_lang.get() {
                                    SharedString::from(format!("Subtitles ({lang})"))
                                } else {
                                    SharedString::from("Subtitles (On)")
                                }
                            },
                            hud_icon_px,
                            move || {
                                store.captions_enabled.get()
                                    || store.active_enhancement_popover.get()
                                        == EnhancementPopover::SubtitlePicker
                            },
                            true,
                            palette_fn,
                            move || {
                                ui_state.player_gear_open.set(false);
                                toggle_popover(store, EnhancementPopover::SubtitlePicker);
                            },
                        ))
                        .child(ui_borderless_icon_tooltip_button_scaled(
                            IconId::Settings,
                            move || store.tr("player.settings.title"),
                            hud_icon_px,
                            move || ui_state.player_gear_open.get(),
                            true,
                            palette_fn,
                            move || {
                                let next = !ui_state.player_gear_open.get_untracked();
                                ui_state.player_gear_open.set(next);
                                if next {
                                    store
                                        .active_enhancement_popover
                                        .set(EnhancementPopover::None);
                                }
                            },
                        ))
                        .child(ui_borderless_icon_tooltip_button_scaled(
                            IconId::MiniPlayer,
                            "Mini-Player",
                            hud_icon_px,
                            move || store.mini_player_open.get(),
                            true,
                            palette_fn,
                            move || store.toggle_mini_player(),
                        ))
                        .child(ui_borderless_icon_tooltip_button_scaled(
                            IconId::Theater,
                            move || store.tr("player.theater_mode"),
                            hud_icon_px,
                            move || matches!(store.viewing_mode.get(), ViewingMode::Theatre),
                            true,
                            palette_fn,
                            move || {
                                if store.is_fullscreen_untracked() {
                                    store.exit_fullscreen();
                                }
                                store.viewing_mode.update(|m| {
                                    *m = match *m {
                                        ViewingMode::Theatre => ViewingMode::Standard,
                                        _ => ViewingMode::Theatre,
                                    };
                                });
                            },
                        ))
                        .child(is_fullscreen_stage.then(move || {
                            ui_hud_chip(
                                move || store.tr("watch.exit_fullscreen_hint"),
                                || true,
                                move || store.exit_fullscreen(),
                            )
                        }))
                        .child(ui_borderless_icon_tooltip_button_scaled(
                            IconId::Fullscreen,
                            move || {
                                if store.is_fullscreen() {
                                    SharedString::from("Exit Fullscreen (F)")
                                } else {
                                    SharedString::from("Fullscreen (F)")
                                }
                            },
                            hud_icon_px,
                            move || store.is_fullscreen(),
                            true,
                            palette_fn,
                            move || store.toggle_fullscreen(),
                        ))
                        .child(view().w(px(1.0)).h(px(18.0)).mx_1().bg(move || {
                            theme()
                                .color("hud-foreground")
                                .unwrap_or_else(|| theme().primary_foreground)
                                .opacity(0.22)
                        }))
                        // Far-right Windows-taskbar-style Auto-Hide / Pin HUD toggle
                        .child(
                            button()
                                .accessibility_label(move || {
                                    if hud_auto_hide_memo.get() {
                                        Some(SharedString::from(
                                            "Auto-Hide HUD On (click to pin HUD)",
                                        ))
                                    } else {
                                        Some(SharedString::from(
                                            "HUD Pinned (click to auto-hide like taskbar)",
                                        ))
                                    }
                                })
                                .selected(move || !hud_auto_hide_memo.get())
                                .on_press(move || {
                                    let next = !store
                                        .settings
                                        .with_untracked(|s| s.player.enhancements.hud_auto_hide);
                                    store.update_settings(|s| {
                                        s.player.enhancements.hud_auto_hide = next;
                                    });
                                })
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
                                            text(move || {
                                                if hud_auto_hide_memo.get() {
                                                    SharedString::from(
                                                        "Auto-Hide HUD On (click to pin)",
                                                    )
                                                } else {
                                                    SharedString::from(
                                                        "Pin HUD (click to auto-hide like taskbar)",
                                                    )
                                                }
                                            })
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                theme()
                                                    .color("hud-foreground")
                                                    .unwrap_or_else(|| theme().background)
                                            }),
                                        ),
                                )
                                .w(move || Length::from(px((hud_icon_px() + 8.0).max(32.0))))
                                .h(move || Length::from(px((hud_icon_px() + 6.0).max(32.0))))
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .bg(move || {
                                    if !hud_auto_hide_memo.get() {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                            .opacity(0.18)
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .transition_colors()
                                .duration(MOTION_INSTANT_MS)
                                .hover(|s| {
                                    s.bg(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                            .opacity(0.24)
                                    })
                                })
                                .child(dynamic(move || {
                                    ui_icon(
                                        if hud_auto_hide_memo.get() {
                                            IconId::PinAutoHide
                                        } else {
                                            IconId::Pin
                                        },
                                        palette_fn,
                                        || ecclesia_tube_core::IconColorMode::Monochrome,
                                        "hud-foreground",
                                        move || (hud_icon_px() * 0.86).clamp(22.0, 32.0),
                                    )
                                })),
                        ),
                ),
        )
}

/// Dark translucent In-Player Settings Gear popover for Cinema Modern HUD (`Stable Volume`,
/// `Voice Boost`, `SponsorBlock`, `Autoplay Next`, `Sleep Timer`, `Playback Speed`,
/// `Audio Track`, `Quality`, and `Stats for Nerds`).
fn render_in_player_settings_popover(store: AppStore, ui_state: WatchUiState) -> View {
    let palette_fn = move || store.current_palette();
    let open_sub = move |target: EnhancementPopover| {
        ui_state.player_gear_open.set(false);
        store.active_enhancement_popover.set(target);
        if target == EnhancementPopover::AudioTrackPicker {
            store.refresh_audio_output_devices();
        }
    };

    view()
        .w(px(296.0))
        .p_3()
        .gap_1()
        .rounded_xl()
        .bg(move || {
            theme()
                .color("hud-scrim")
                .unwrap_or_else(|| AdaptiveColor::from(black()))
                .opacity(0.95)
        })
        .border_1()
        .border_color(move || {
            theme()
                .color("hud-foreground")
                .unwrap_or_else(|| theme().primary_foreground)
                .opacity(0.16)
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .pb_1()
                .child(
                    text(move || store.tr("player.settings.title"))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || {
                            theme()
                                .color("hud-foreground")
                                .unwrap_or_else(|| theme().primary_foreground)
                        }),
                )
                .child(
                    button()
                        .accessibility_label("Close player settings")
                        .on_press(move || ui_state.player_gear_open.set(false))
                        .p_1()
                        .rounded_sm()
                        .hover(|s| {
                            s.bg(move || {
                                theme()
                                    .color("hud-foreground")
                                    .unwrap_or_else(|| theme().primary_foreground)
                                    .opacity(0.16)
                            })
                        })
                        .child(icon_svg(
                            IconId::CloseSmall,
                            palette_fn,
                            "hud-foreground",
                            14.0,
                        )),
                ),
        )
        .child(render_gear_row(
            move || store.tr("player.settings.stable_volume"),
            move || {
                if store.settings.with(|s| s.player.loudness_normalization) {
                    SharedString::from("On")
                } else {
                    SharedString::from("Off")
                }
            },
            move || {
                let next = !store
                    .settings
                    .with_untracked(|s| s.player.loudness_normalization);
                store.update_settings(|s| s.player.loudness_normalization = next);
            },
        ))
        .child(render_gear_row(
            move || store.tr("player.settings.voice_boost"),
            move || {
                let (on, gain) = store.settings.with(|s| {
                    (
                        s.player.enhancements.audio.boost_enabled,
                        s.player.enhancements.audio.volume_boost,
                    )
                });
                if on && gain > 1.01 {
                    SharedString::from(format!("{gain:.1}x >"))
                } else {
                    SharedString::from("Off >")
                }
            },
            move || open_sub(EnhancementPopover::AudioBoost),
        ))
        .child(render_gear_row(
            || SharedString::from("SponsorBlock"),
            move || {
                if store.settings.with(|s| s.enrichment.sponsorblock_enabled) {
                    SharedString::from("On >")
                } else {
                    SharedString::from("Off >")
                }
            },
            move || open_sub(EnhancementPopover::SponsorSubmit),
        ))
        .child(render_gear_row(
            move || store.tr("player.settings.autoplay"),
            move || {
                if store.settings.with(|s| s.player.autoplay_queue) {
                    SharedString::from("On")
                } else {
                    SharedString::from("Off")
                }
            },
            move || {
                let next = !store.settings.with_untracked(|s| s.player.autoplay_queue);
                store.update_settings(|s| s.player.autoplay_queue = next);
            },
        ))
        .child(render_gear_row(
            move || store.tr("player.settings.sleep_timer"),
            move || {
                let hrs = store
                    .settings
                    .with(|s| s.player.autoplay_idle_interruption_hours);
                SharedString::from(format!("{hrs}h"))
            },
            move || {
                store.update_settings(|s| {
                    s.player.autoplay_idle_interruption_hours =
                        match s.player.autoplay_idle_interruption_hours {
                            1 => 2,
                            2 => 3,
                            3 => 6,
                            _ => 1,
                        };
                });
            },
        ))
        .child(render_gear_row(
            || SharedString::from("Playback Speed"),
            move || {
                SharedString::from(format!(
                    "{:.2}x >",
                    store.playback.with(|p| p.playback_rate)
                ))
            },
            move || open_sub(EnhancementPopover::SpeedControl),
        ))
        .child(render_gear_row(
            || SharedString::from("Audio Track"),
            move || {
                let tid = store.active_audio_track_id.get();
                if tid.is_empty() || tid == "auto" {
                    SharedString::from("Original >")
                } else {
                    SharedString::from(format!("#{tid} >"))
                }
            },
            move || open_sub(EnhancementPopover::AudioTrackPicker),
        ))
        .child(render_gear_row(
            || SharedString::from("Quality"),
            move || {
                SharedString::from(format!(
                    "{} >",
                    quality_label(store.playback.with(|p| p.active_quality))
                ))
            },
            move || open_sub(EnhancementPopover::QualityPicker),
        ))
        .child(render_gear_row(
            || SharedString::from("Stats for Nerds"),
            move || {
                if store.stats_for_nerds.get() {
                    SharedString::from("On")
                } else {
                    SharedString::from("Off")
                }
            },
            move || store.toggle_stats_for_nerds(),
        ))
        .child(render_gear_row(
            || SharedString::from("All Player Settings"),
            || SharedString::from("Open >"),
            move || {
                ui_state.player_gear_open.set(false);
                store.open_settings(SettingsCategory::Player);
            },
        ))
}

fn render_gear_row(
    label: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .px_2()
        .py(px(6.0))
        .rounded_md()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .hover(|s| {
            s.bg(move || {
                theme()
                    .color("hud-foreground")
                    .unwrap_or_else(|| theme().primary_foreground)
                    .opacity(0.14)
            })
        })
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    theme()
                        .color("hud-foreground")
                        .unwrap_or_else(|| theme().primary_foreground)
                }),
        )
        .child(text(value).text_xs().tabular_nums().text_color(move || {
            theme()
                .color("hud-muted")
                .unwrap_or_else(|| theme().muted_foreground)
        }))
}

/// Slim borderless single-row customizable icon-only Enhancement Controls bar positioned directly
/// below the Cinema Modern video player (`ControlBarPlacement::BelowPlayer`).
fn render_cinema_modern_controls_bar(store: AppStore, wide_now: bool) -> impl IntoElement {
    let controls_memo = computed(move || {
        store.settings.with(|s| {
            (
                s.player.enhancements.visible_controls,
                s.player.enhancements.center_control_bar_expanded,
            )
        })
    });

    dynamic(move || {
        let (controls, center_expanded) = controls_memo.get();
        let row = view()
            .w_full()
            .py(px(2.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(2.0))
                    .px_2()
                    .py(px(2.0))
                    .rounded_full()
                    .bg(move || theme().secondary)
                    .child(render_custom_controls_cluster(store, controls, false)),
            );
        if wide_now && center_expanded {
            row.justify_center()
        } else {
            row.justify_start()
        }
    })
}

/// Renders the enabled subset of [`EnhancementBarControls`] using borderless monochrome icon
/// buttons with dark pill hover tooltips (`on_dark_surface = false` below player; `true` inside
/// the dark video HUD overlay).
fn render_custom_controls_cluster(
    store: AppStore,
    controls: EnhancementBarControls,
    on_dark_surface: bool,
) -> View {
    let palette_fn = move || store.current_palette();
    let ext_preset = move || store.settings.with(|s| s.player.external_player);

    let mut row = view().flex_row().flex_wrap().items_center().gap_1();

    if controls.loop_video {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::RepeatOne,
            move || {
                if store.watch_looping.get() {
                    SharedString::from("Loop Video (On)")
                } else {
                    SharedString::from("Loop Video")
                }
            },
            move || store.watch_looping.get(),
            on_dark_surface,
            palette_fn,
            move || store.toggle_loop_video(),
        ));
    }
    if controls.stop_playback {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::StopSquare,
            move || store.tr("controls.icon.stop_playback"),
            || false,
            on_dark_surface,
            palette_fn,
            move || store.stop_playback(),
        ));
    }
    if controls.volume_booster {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::VolumeBoost,
            move || {
                let (on, gain) = store.settings.with(|s| {
                    (
                        s.player.enhancements.audio.boost_enabled,
                        s.player.enhancements.audio.volume_boost,
                    )
                });
                if on && gain > 1.01 {
                    SharedString::from(format!("Audio Booster ({gain:.1}x)"))
                } else {
                    SharedString::from("Audio Booster (1.0x)")
                }
            },
            move || {
                store.active_enhancement_popover.get() == EnhancementPopover::AudioBoost
                    || store.settings.with(|s| {
                        s.player.enhancements.audio.boost_enabled
                            && s.player.enhancements.audio.volume_boost > 1.01
                    })
            },
            on_dark_surface,
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::AudioBoost),
        ));
    }
    if controls.focus_mode {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::FocusScreen,
            move || {
                if store.focus_mode.get() {
                    SharedString::from("Focus Mode (On)")
                } else {
                    SharedString::from("Distraction-Free Focus Mode")
                }
            },
            move || store.focus_mode.get(),
            on_dark_surface,
            palette_fn,
            move || store.toggle_focus_mode(),
        ));
    }
    if controls.cinema_mode {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::CinemaDim,
            move || {
                let (on, opacity) = store.settings.with(|s| {
                    (
                        s.player.enhancements.cinema.enabled,
                        s.player.enhancements.cinema.backdrop_opacity,
                    )
                });
                if on {
                    SharedString::from(format!("Cinema Dimming ({:.0}%)", opacity * 100.0))
                } else {
                    SharedString::from("Cinema Dimming")
                }
            },
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.cinema.enabled)
            },
            on_dark_surface,
            palette_fn,
            move || store.toggle_cinema_dimming(),
        ));
    }
    if controls.theater_mode && !on_dark_surface {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::ExpandPlayer,
            move || store.tr("player.theater_mode"),
            move || matches!(store.viewing_mode.get(), ViewingMode::Theatre),
            on_dark_surface,
            palette_fn,
            move || {
                if store.is_fullscreen_untracked() {
                    store.exit_fullscreen();
                }
                store.viewing_mode.update(|m| {
                    *m = match *m {
                        ViewingMode::Theatre => ViewingMode::Standard,
                        _ => ViewingMode::Theatre,
                    };
                });
            },
        ));
    }
    if controls.popout_pip {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::PictureInPicture,
            "Pop-up Picture-in-Picture",
            move || store.pip_window_open.get(),
            on_dark_surface,
            palette_fn,
            move || store.pip_window_open.update(|v| *v = !*v),
        ));
    }
    if controls.speed_decrease {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::SpeedDown,
            "Decrease Speed (-0.05x)",
            || false,
            on_dark_surface,
            palette_fn,
            move || store.adjust_speed_fine(-1),
        ));
    }
    if controls.speed_indicator {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::Speed,
            move || {
                SharedString::from(format!(
                    "Playback Speed ({:.2}x)",
                    store.playback.with(|p| p.playback_rate)
                ))
            },
            move || {
                store.active_enhancement_popover.get() == EnhancementPopover::SpeedControl
                    || (store.playback.with(|p| p.playback_rate) - 1.0).abs() > 0.01
            },
            on_dark_surface,
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::SpeedControl),
        ));
    }
    if controls.speed_increase {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::SpeedUp,
            "Increase Speed (+0.05x)",
            || false,
            on_dark_surface,
            palette_fn,
            move || store.adjust_speed_fine(1),
        ));
    }
    if controls.video_filters {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::VideoFilters,
            move || {
                let (on, preset) = store.settings.with(|s| {
                    (
                        s.player.enhancements.filters.enabled,
                        s.player.enhancements.filters.preset,
                    )
                });
                if on && preset != VideoFilterPreset::Normal {
                    SharedString::from(format!("Video Filters ({})", filter_short_name(preset)))
                } else {
                    SharedString::from("Video Filters")
                }
            },
            move || {
                store.active_enhancement_popover.get() == EnhancementPopover::VideoFilters
                    || store
                        .settings
                        .with(|s| s.player.enhancements.filters.enabled)
            },
            on_dark_surface,
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::VideoFilters),
        ));
    }
    if controls.flip_horizontal {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::FlipHorizontal,
            "Flip Horizontal",
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.transform.flip_horizontal)
            },
            on_dark_surface,
            palette_fn,
            move || store.flip_video_horizontal(),
        ));
    }
    if controls.flip_vertical {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::FlipVertical,
            "Flip Vertical",
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.transform.flip_vertical)
            },
            on_dark_surface,
            palette_fn,
            move || store.flip_video_vertical(),
        ));
    }
    if controls.rotate_video {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::RotateCw,
            move || {
                let deg = store
                    .settings
                    .with(|s| s.player.enhancements.transform.rotation.degrees());
                if deg == 0 {
                    SharedString::from("Rotate 90 deg")
                } else {
                    SharedString::from(format!("Rotate 90 deg ({deg} deg)"))
                }
            },
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.transform.rotation != VideoRotation::Deg0)
            },
            on_dark_surface,
            palette_fn,
            move || store.rotate_video_90(),
        ));
    }
    if controls.screenshot {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::Screenshot,
            "Capture Screenshot",
            || false,
            on_dark_surface,
            palette_fn,
            move || store.capture_screenshot(),
        ));
    }
    if controls.shortcuts {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::Keyboard,
            "Keyboard Shortcuts (Shift+?)",
            move || store.shortcuts_modal_open.get(),
            on_dark_surface,
            palette_fn,
            move || store.shortcuts_modal_open.update(|v| *v = !*v),
        ));
    }
    if controls.stats_overlay {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::CodeBrackets,
            "Stats for Nerds",
            move || store.stats_for_nerds.get(),
            on_dark_surface,
            palette_fn,
            move || store.toggle_stats_for_nerds(),
        ));
    }
    if controls.ab_loop && !on_dark_surface {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::Loop,
            "A-B Loop",
            move || {
                store.playback.with(|p| p.ab_loop.is_some())
                    || store.active_enhancement_popover.get() == EnhancementPopover::AbLoopControls
            },
            false,
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::AbLoopControls),
        ));
    }
    if controls.sponsorblock && !on_dark_surface {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::Shield,
            "SponsorBlock",
            move || store.active_enhancement_popover.get() == EnhancementPopover::SponsorSubmit,
            false,
            palette_fn,
            move || toggle_popover(store, EnhancementPopover::SponsorSubmit),
        ));
    }
    if controls.external_player && !on_dark_surface {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::ExternalLink,
            move || {
                SharedString::from(format!(
                    "Open in External Player ({})",
                    preset_display_name(ext_preset())
                ))
            },
            || false,
            false,
            palette_fn,
            move || {
                let preset = store.settings.with_untracked(|s| s.player.external_player);
                store.launch_active_in_external_player(preset);
            },
        ));
    }
    if controls.settings {
        row = row.child(ui_borderless_icon_tooltip_button(
            IconId::Settings,
            "Player Settings",
            || false,
            on_dark_surface,
            palette_fn,
            move || store.open_settings(SettingsCategory::Player),
        ));
    }

    row
}

/// Airy Cinema Modern Watch metadata: bold `20 px` title, `40 px` circular channel avatar +
/// solid `Subscribe` pill on the left, borderless soft `rounded-full` action pills (`Like |
/// Dislike`, `Share`, `Download`, `Save`, `...`) on the right, borderless rounded description
/// card, and airy borderless Comments stream.
fn render_cinema_modern_metadata(
    store: AppStore,
    video: &ecclesia_tube_core::VideoDetails,
    prefs: WatchMetaPrefs,
    ui_state: WatchUiState,
) -> View {
    let palette_fn = move || store.current_palette();
    let dearrow_enabled = prefs.dearrow_titles_enabled && prefs.dearrow_apply_on_watch_page;
    let dearrow_title = store
        .dearrow
        .with(|d| d.as_ref().and_then(|b| b.title.clone()));
    let show_orig = store.show_original_title.get();
    let effective_title = if dearrow_enabled && !show_orig {
        dearrow_title.unwrap_or_else(|| video.summary.title.clone())
    } else {
        video.summary.title.clone()
    };
    let display_title = format_display_title(&effective_title, prefs.calm_titles);

    let summary_queue = video.summary.clone();
    let summary_play_next = video.summary.clone();
    let summary_bookmark = video.summary.clone();
    let summary_picker = video.summary.clone();
    let summary_dl = video.summary.clone();
    let summary_dl_audio = video.summary.clone();
    let cid = video.summary.channel_id.clone();
    let cname = video.summary.channel_name.clone();
    let cid_sub = cid.clone();
    let cname_sub = cname.clone();
    let channel_avatar = video.channel_avatar_url.clone();
    let channel_verified = video.channel_verified;
    let parental_unlocked = store.parental_unlocked.get();

    let is_subscribed = store
        .subscriptions
        .with(|subs| subs.iter().any(|s| s.channel_id == cid));
    let hide_unsub = is_subscribed && prefs.hide_unsubscribe_button && !parental_unlocked;
    let disable_ch_links = prefs.disable_channel_links && !parental_unlocked;
    let ryd_enabled = prefs.return_dislikes_enabled && !prefs.hide_like_counts;
    let dislike_stats = store.dislike_stats.get();
    let focus_on = store.focus_mode.get();
    let comments_in_drawer = prefs.comments_beside_video && store.context_drawer_open.get();
    let likes_display = dislike_stats
        .map(|s| s.likes)
        .or(video.like_count)
        .map(format_compact_count);
    let dislikes_display = if ryd_enabled {
        dislike_stats.map(|s| format_compact_count(s.dislikes))
    } else {
        None
    };

    view()
        .gap_3()
        // Bold 20 px title + optional DeArrow toggle
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(display_title)
                        .flex_1()
                        .min_w(px(240.0))
                        .role(AccessibilityRole::Header)
                        .selectable(true)
                        .text_size(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(dearrow_enabled.then(|| {
                    ui_pill_toggle(
                        if show_orig {
                            "Original Title"
                        } else {
                            "DeArrow Clean Title"
                        },
                        move || {
                            if store.show_original_title.get() {
                                PillState::Inactive
                            } else {
                                PillState::Selected
                            }
                        },
                        move || store.show_original_title.update(|v| *v = !*v),
                    )
                })),
        )
        // Channel info (left) + borderless soft rounded-full pills (right)
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child((!prefs.hide_uploader_names).then(|| {
                            let avatar_el = match channel_avatar {
                                Some(url) if !url.trim().is_empty() => image(url)
                                    .w(px(40.0))
                                    .h(px(40.0))
                                    .rounded_full()
                                    .object_fit(ResizeMode::Cover)
                                    .into_element(),
                                _ => {
                                    let initial = cname
                                        .trim()
                                        .chars()
                                        .next()
                                        .map(|c| c.to_uppercase().to_string())
                                        .unwrap_or_else(|| "C".to_owned());
                                    view()
                                        .w(px(40.0))
                                        .h(px(40.0))
                                        .rounded_full()
                                        .bg(move || theme().secondary)
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            text(initial)
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().secondary_foreground),
                                        )
                                        .into_element()
                                }
                            };
                            let cname_label = cname.clone();
                            let name_el = if disable_ch_links {
                                text(cname_label)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().foreground)
                                    .into_element()
                            } else {
                                button()
                                    .on_press(move || {
                                        store.open_channel(cid.clone(), Some(cname.clone()));
                                    })
                                    .rounded_sm()
                                    .hover(|s| s.opacity(0.8))
                                    .child(
                                        text(cname_label)
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().foreground),
                                    )
                                    .into_element()
                            };
                            let sub_line = if channel_verified {
                                "Verified channel"
                            } else {
                                "Channel"
                            };
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(avatar_el)
                                .child(
                                    view().child(name_el).child(
                                        text(sub_line)
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    ),
                                )
                        }))
                        .child((!hide_unsub).then(move || {
                            if is_subscribed {
                                ui_soft_pill_button("Subscribed", move || {
                                    store.toggle_subscription(cid_sub.clone(), cname_sub.clone());
                                })
                                .into_element()
                            } else {
                                ui_solid_pill_button("Subscribe", false, move || {
                                    store.toggle_subscription(cid_sub.clone(), cname_sub.clone());
                                })
                                .into_element()
                            }
                        })),
                )
                // Soft borderless rounded-full action pills on right
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child((!prefs.hide_like_counts).then(|| {
                            view()
                                .flex_row()
                                .items_center()
                                .min_h(px(34.0))
                                .px_3()
                                .gap_2()
                                .rounded_full()
                                .bg(move || theme().secondary)
                                .child(icon_svg(IconId::ThumbUp, palette_fn, "foreground", 16.0))
                                .child(
                                    text(likes_display.unwrap_or_else(|| "Like".to_owned()))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .tabular_nums()
                                        .text_color(move || theme().secondary_foreground),
                                )
                                .child(view().w(px(1.0)).h(px(16.0)).bg(move || theme().border))
                                .child(icon_svg(IconId::ThumbDown, palette_fn, "foreground", 16.0))
                                .child(dislikes_display.map(|dis| {
                                    text(dis)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .tabular_nums()
                                        .text_color(move || theme().secondary_foreground)
                                }))
                        }))
                        .child((!prefs.hide_sharing_actions).then(move || {
                            button()
                                .on_press(move || {
                                    toggle_popover(store, EnhancementPopover::ShareAndQr);
                                })
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .min_h(px(34.0))
                                .px(px(14.0))
                                .rounded_full()
                                .bg(move || theme().secondary)
                                .hover(|s| s.bg(move || theme().accent))
                                .child(icon_svg(IconId::Share, palette_fn, "foreground", 16.0))
                                .child(
                                    text("Share")
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().secondary_foreground),
                                )
                        }))
                        .child(
                            button()
                                .on_press(move || {
                                    store.enqueue_download(
                                        &summary_dl,
                                        DownloadKind::VideoAndAudio,
                                        MediaQuality::P1080,
                                    );
                                })
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .min_h(px(34.0))
                                .px(px(14.0))
                                .rounded_full()
                                .bg(move || theme().secondary)
                                .hover(|s| s.bg(move || theme().accent))
                                .child(icon_svg(IconId::Downloads, palette_fn, "foreground", 16.0))
                                .child(
                                    text("Download")
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().secondary_foreground),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    store.open_playlist_picker(summary_picker.clone());
                                })
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .min_h(px(34.0))
                                .px(px(14.0))
                                .rounded_full()
                                .bg(move || theme().secondary)
                                .hover(|s| s.bg(move || theme().accent))
                                .child(icon_svg(IconId::Bookmark, palette_fn, "foreground", 16.0))
                                .child(
                                    text("Save")
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().secondary_foreground),
                                ),
                        )
                        .child(
                            button()
                                .accessibility_label("More video actions")
                                .selected(move || ui_state.more_actions_open.get())
                                .on_press(move || {
                                    ui_state.more_actions_open.update(|v| *v = !*v);
                                })
                                .w(px(34.0))
                                .h(px(34.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(move || {
                                    if ui_state.more_actions_open.get() {
                                        theme().accent
                                    } else {
                                        theme().secondary
                                    }
                                })
                                .hover(|s| s.bg(move || theme().accent))
                                .child(icon_svg(IconId::More, palette_fn, "foreground", 16.0)),
                        ),
                ),
        )
        // Compact overflow action strip toggled by `...` pill
        .child(when(
            move || ui_state.more_actions_open.get(),
            move || {
                let q_vid = summary_queue.clone();
                let next_vid = summary_play_next.clone();
                let bm_vid = summary_bookmark.clone();
                let dl_aud = summary_dl_audio.clone();
                view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(ui_soft_pill_button("+ Queue", move || {
                        store.enqueue_video(q_vid.clone());
                    }))
                    .child(ui_soft_pill_button("Play Next", move || {
                        store.play_next_insert(next_vid.clone());
                    }))
                    .child(ui_soft_pill_button("Bookmark", move || {
                        store.quick_bookmark(bm_vid.clone());
                    }))
                    .child(ui_soft_pill_button("Download Audio", move || {
                        store.enqueue_download(
                            &dl_aud,
                            DownloadKind::AudioOnly,
                            MediaQuality::Auto,
                        );
                    }))
                    .child(ui_soft_pill_button("Channel Overrides", move || {
                        toggle_popover(store, EnhancementPopover::ChannelOverrides);
                    }))
                    .child(ui_soft_pill_button("Reload", move || {
                        store.reload_watch_preserving_time();
                    }))
                    .child(ui_soft_pill_button(
                        move || {
                            if store.context_drawer_open.get() {
                                SharedString::from("Hide Drawer")
                            } else {
                                SharedString::from("Show Drawer")
                            }
                        },
                        move || store.toggle_context_drawer(),
                    ))
                    .child(
                        (prefs.watched_progress_mode == WatchedProgressMode::Manual).then(
                            move || {
                                ui_soft_pill_button("Save Progress", move || {
                                    store.save_current_watch_progress();
                                })
                            },
                        ),
                    )
            },
        ))
        // Opt-in Return Dislike ratio strip
        .child(ryd_enabled.then_some(dislike_stats).flatten().map(|stats| {
            let total = (stats.likes + stats.dislikes).max(1);
            let pct = (stats.likes as f32 / total as f32) * 100.0;
            view()
                .w_full()
                .px_3()
                .py_2()
                .gap_1()
                .rounded_xl()
                .bg(move || theme().secondary)
                .child(
                    text(format!(
                        "Community Rating (opt-in): {} likes / {} dislikes ({pct:.1}%)",
                        format_compact_count(stats.likes),
                        format_compact_count(stats.dislikes),
                    ))
                    .text_xs()
                    .tabular_nums()
                    .text_color(move || theme().secondary_foreground),
                )
                .child(ui_progress_bar(move || pct, "Like to dislike ratio"))
        }))
        // Soft borderless rounded-xl Description card with inline `...more` / `Show less`
        .child((!prefs.hide_description).then(|| {
            let expanded = store.description_expanded.get();
            let desc = video.description.clone();
            let chapters = video.chapters.clone();
            let desc_timestamps = extract_timestamps_from_text(&desc);
            let desc_hashtags = extract_hashtags_from_text(&desc);
            let active_ch = ui_state.active_chapter;
            let views_line = (!prefs.hide_view_counts)
                .then_some(video.summary.view_count)
                .flatten()
                .map(|v| format!("{} views", format_compact_count(v)));

            view()
                .w_full()
                .p_3()
                .gap_2()
                .rounded_xl()
                .bg(move || theme().secondary)
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(views_line.map(|vl| {
                            text(vl)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || theme().foreground)
                        }))
                        .children(desc_hashtags.into_iter().map(move |tag| {
                            let open_tag = tag.clone();
                            button()
                                .on_press(move || store.open_hashtag(open_tag.clone()))
                                .hover(|s| s.opacity(0.8))
                                .child(
                                    text(format!("#{tag}"))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            theme()
                                                .color("icon-blue")
                                                .unwrap_or_else(|| theme().primary)
                                        }),
                                )
                        })),
                )
                .child(
                    text(if desc.is_empty() {
                        "No video description available.".to_owned()
                    } else {
                        desc
                    })
                    .selectable(true)
                    .number_of_lines(if expanded { 40u32 } else { 3u32 })
                    .text_sm()
                    .text_color(move || theme().foreground),
                )
                .child(
                    (expanded && !chapters.is_empty() && !prefs.hide_chapters).then(|| {
                        let mut row = view().flex_row().flex_wrap().gap_1();
                        for (idx, ch) in chapters.into_iter().enumerate() {
                            let start = ch.start_secs as f64;
                            row = row.child(ui_pill_toggle(
                                format!("{} {}", format_duration(ch.start_secs), ch.title),
                                move || {
                                    if active_ch.get() == Some(idx) {
                                        PillState::Selected
                                    } else {
                                        PillState::Inactive
                                    }
                                },
                                move || store.seek_to(start),
                            ));
                        }
                        row
                    }),
                )
                .child(
                    (expanded && video.chapters.is_empty() && !desc_timestamps.is_empty()).then(
                        || {
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for (label, secs) in desc_timestamps {
                                row = row.child(
                                    button()
                                        .on_press(move || store.seek_to(secs as f64))
                                        .child(ui_timestamp_pill(label)),
                                );
                            }
                            row
                        },
                    ),
                )
                .child(
                    button()
                        .on_press(move || store.description_expanded.update(|v| *v = !*v))
                        .self_start()
                        .hover(|s| s.opacity(0.8))
                        .child(
                            text(if expanded { "Show less" } else { "...more" })
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        ),
                )
        }))
        // Clean borderless Comments stream below description
        .child(
            (!prefs.hide_comments && !focus_on && !comments_in_drawer).then(|| {
                render_cinema_modern_comments(
                    store,
                    prefs.hide_comment_likes,
                    prefs.hide_comment_avatars,
                    ui_state,
                )
            }),
        )
}

/// Airy borderless Comments stream (`N Comments`, `Sort by`, circular `36 px` avatars, replies,
/// clickable blue `ui_timestamp_pill` badges) matching Cinema Modern visual language.
fn render_cinema_modern_comments(
    store: AppStore,
    hide_comment_likes: bool,
    hide_comment_avatars: bool,
    ui_state: WatchUiState,
) -> View {
    let palette_fn = move || store.current_palette();
    let query = store.comment_search.get().trim().to_ascii_lowercase();
    let sort_mode = store.comments_sort.get();
    let comments: Vec<Comment> = store
        .comments
        .get()
        .into_iter()
        .filter(|c| {
            query.is_empty()
                || c.text.to_ascii_lowercase().contains(&query)
                || c.author.to_ascii_lowercase().contains(&query)
        })
        .collect();
    let total_count = comments.len();
    let has_more = store.comments_continuation.get().is_some();
    let loading_more = store.comments_loading_more.get();
    let replies_map = store.comment_replies.get();
    let expanded_ids = ui_state.expanded_reply_ids.get();

    let mut list = view().gap_4();
    if comments.is_empty() {
        list = list.child(
            text("No comments loaded for this video yet.")
                .text_xs()
                .text_color(move || theme().muted_foreground),
        );
    } else {
        for c in comments {
            let cid = c.id.clone();
            let like_count = c.like_count;
            let reply_count = c.reply_count;
            let is_expanded = expanded_ids.contains(&cid);
            let loaded_replies = replies_map.get(&cid).cloned();
            let timestamps = extract_timestamps_from_text(&c.text);
            let avatar_el = (!hide_comment_avatars).then(|| render_modern_comment_avatar(&c, 36.0));
            let author = c.author;
            let published = c.published_label;
            let is_pinned = c.is_pinned;
            let is_hearted = c.is_hearted;

            let cid_toggle = cid.clone();
            let cid_fetch = cid.clone();
            let has_loaded = loaded_replies.is_some();

            let mut body_col = view()
                .flex_1()
                .min_w(px(0.0))
                .gap_1()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            text(author)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text(published)
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(is_pinned.then(|| ui_badge("Pinned", BadgeTone::Primary)))
                        .child(is_hearted.then(|| ui_badge("Hearted", BadgeTone::Success))),
                )
                .child(
                    text(c.text)
                        .selectable(true)
                        .text_sm()
                        .text_color(move || theme().foreground),
                );

            if !timestamps.is_empty() {
                let mut chips = view().flex_row().flex_wrap().gap_1();
                for (ts_label, secs) in timestamps {
                    chips = chips.child(
                        button()
                            .on_press(move || store.seek_to(secs as f64))
                            .child(ui_timestamp_pill(ts_label)),
                    );
                }
                body_col = body_col.child(chips);
            }

            body_col = body_col.child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .pt_1()
                    .child((!hide_comment_likes).then(|| {
                        view()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(icon_svg(
                                IconId::ThumbUp,
                                palette_fn,
                                "muted-foreground",
                                13.0,
                            ))
                            .child(
                                text(format_compact_count(like_count))
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground),
                            )
                    }))
                    .child((reply_count > 0).then(move || {
                        let lbl = if is_expanded {
                            format!("Hide {reply_count} replies")
                        } else {
                            format!("{reply_count} replies")
                        };
                        button()
                            .on_press(move || {
                                let mut now_open = false;
                                ui_state.expanded_reply_ids.update(|set| {
                                    if set.contains(&cid_toggle) {
                                        set.remove(&cid_toggle);
                                    } else {
                                        set.insert(cid_toggle.clone());
                                        now_open = true;
                                    }
                                });
                                if now_open && !has_loaded {
                                    store.load_comment_replies(&cid_fetch, &cid_fetch);
                                }
                            })
                            .px_2()
                            .py(px(2.0))
                            .rounded_full()
                            .hover(|s| s.bg(move || theme().accent))
                            .child(
                                text(lbl)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || {
                                        theme()
                                            .color("icon-blue")
                                            .unwrap_or_else(|| theme().primary)
                                    }),
                            )
                    })),
            );

            if is_expanded {
                let mut replies_box = view().pt_2().pl_3().gap_2();
                match loaded_replies {
                    Some(list_replies) if !list_replies.is_empty() => {
                        for rep in list_replies {
                            let rep_likes = rep.like_count;
                            let rep_ts = extract_timestamps_from_text(&rep.text);
                            let rep_avatar = (!hide_comment_avatars)
                                .then(|| render_modern_comment_avatar(&rep, 26.0));
                            let mut rep_body = view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap_1()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            text(rep.author)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            text(rep.published_label)
                                                .text_xs()
                                                .text_color(move || theme().muted_foreground),
                                        ),
                                )
                                .child(
                                    text(rep.text)
                                        .selectable(true)
                                        .text_xs()
                                        .text_color(move || theme().foreground),
                                );
                            if !rep_ts.is_empty() {
                                let mut rchips = view().flex_row().flex_wrap().gap_1();
                                for (lbl, secs) in rep_ts {
                                    rchips = rchips.child(
                                        button()
                                            .on_press(move || store.seek_to(secs as f64))
                                            .child(ui_timestamp_pill(lbl)),
                                    );
                                }
                                rep_body = rep_body.child(rchips);
                            }
                            if !hide_comment_likes {
                                rep_body = rep_body.child(
                                    text(format!("{} likes", format_compact_count(rep_likes)))
                                        .text_xs()
                                        .tabular_nums()
                                        .text_color(move || theme().muted_foreground),
                                );
                            }
                            replies_box = replies_box.child(
                                view()
                                    .flex_row()
                                    .items_start()
                                    .gap_2()
                                    .child(rep_avatar)
                                    .child(rep_body),
                            );
                        }
                    }
                    Some(_) => {
                        replies_box = replies_box.child(
                            text("No replies returned for this thread.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    }
                    None => {
                        replies_box = replies_box.child(
                            text("Loading replies...")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        );
                    }
                }
                body_col = body_col.child(replies_box);
            }

            list = list.child(
                view()
                    .flex_row()
                    .items_start()
                    .gap_3()
                    .child(avatar_el)
                    .child(body_col),
            );
        }
    }

    view()
        .w_full()
        .pt_2()
        .gap_3()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(
                            text(format!("{total_count} Comments"))
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            button()
                                .on_press(move || store.toggle_comments_sort())
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .py_1()
                                .rounded_full()
                                .hover(|s| s.bg(move || theme().accent))
                                .child(icon_svg(IconId::Filter, palette_fn, "foreground", 14.0))
                                .child(
                                    text(match sort_mode {
                                        CommentsSort::Top => "Sort by: Top",
                                        CommentsSort::Newest => "Sort by: Newest",
                                    })
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().foreground),
                                ),
                        ),
                )
                .child(
                    ui_input(
                        store.comment_search,
                        "Search comments...".to_owned(),
                        |_| {},
                    )
                    .w(px(210.0)),
                ),
        )
        .child(list)
        .child(has_more.then(move || {
            ui_soft_pill_button(
                if loading_more {
                    "Loading More Comments..."
                } else {
                    "Load More Comments"
                },
                move || store.load_more_comments(),
            )
        }))
}

fn render_modern_comment_avatar(c: &Comment, size_px: f32) -> AnyElement {
    match c.author_avatar_url.clone() {
        Some(url) if !url.trim().is_empty() => image(url)
            .w(px(size_px))
            .h(px(size_px))
            .rounded_full()
            .object_fit(ResizeMode::Cover)
            .into_element(),
        _ => {
            let initial = c
                .author
                .trim()
                .trim_start_matches('@')
                .chars()
                .next()
                .map(|ch| ch.to_uppercase().to_string())
                .unwrap_or_else(|| "?".to_owned());
            view()
                .w(px(size_px))
                .h(px(size_px))
                .rounded_full()
                .bg(move || theme().secondary)
                .items_center()
                .justify_center()
                .child(
                    text(initial)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().secondary_foreground),
                )
                .into_element()
        }
    }
}

/// Refined Right Context Drawer for `UiLayoutStyle::CinemaModern`, retaining the `220..=640 px`
/// drag-resize splitter & `0 px` hide toggle while organizing content into:
/// 1. Top `"In this video"` rounded card (`Chapters` with thumbnail previews + `ui_timestamp_pill`
///    + Share/Loop icons, `Transcript`, `Notes`, `Chat`, optional `Comments`),
/// 2. Collapsible Watch Queue card (`Next: ...` summary bar vs full numbered list), and
/// 3. Filterable Related recommendations (`All`, `From <Channel>`, `Related`) with borderless
///    `168x94` horizontal cards.
fn render_cinema_modern_drawer(
    store: AppStore,
    video: &ecclesia_tube_core::VideoDetails,
    prefs: WatchDrawerPrefs,
    ui_state: WatchUiState,
) -> View {
    let palette_fn = move || store.current_palette();
    let focus_on = store.focus_mode.get();
    let active_tab = ui_state.in_video_tab.get();
    let card_open = ui_state.in_video_card_open.get();
    let show_chapters = !prefs.hide_chapters && prefs.chapters_beside_video;
    let show_chat = !prefs.hide_live_chat && !focus_on;
    let show_comments = prefs.comments_beside_video && !prefs.hide_comments && !focus_on;
    let effective_tab = match active_tab {
        ModernInVideoTab::Chapters if !show_chapters => ModernInVideoTab::Transcript,
        ModernInVideoTab::LiveChat if !show_chat => ModernInVideoTab::Transcript,
        ModernInVideoTab::Comments if !show_comments => {
            if show_chapters {
                ModernInVideoTab::Chapters
            } else {
                ModernInVideoTab::Transcript
            }
        }
        other => other,
    };
    let chapters = video.chapters.clone();
    let active_vid = video.summary.id.clone();
    let fallback_thumb = video.summary.thumbnail_url.clone();

    let tab_btn = move |label: &'static str, target: ModernInVideoTab| {
        if effective_tab == target {
            ui_solid_pill_button(label, false, move || ui_state.in_video_tab.set(target))
                .into_element()
        } else {
            ui_soft_pill_button(label, move || ui_state.in_video_tab.set(target)).into_element()
        }
    };

    let in_video_section = if !card_open {
        view()
            .w_full()
            .px_3()
            .py_2()
            .rounded_xl()
            .border_1()
            .border_color(move || theme().border)
            .bg(move || theme().card)
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(move || store.tr("drawer.in_this_video"))
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().card_foreground),
            )
            .child(ui_soft_pill_button("Show", move || {
                ui_state.in_video_card_open.set(true);
            }))
    } else {
        let body: AnyElement = match effective_tab {
            ModernInVideoTab::Chapters => {
                let active_ch = ui_state.active_chapter;
                let mut col = view().gap_1();
                if chapters.is_empty() {
                    col = col.child(
                        text("No chapter markers parsed for this video.")
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    );
                } else {
                    for (idx, ch) in chapters.into_iter().enumerate() {
                        let start_u64 = ch.start_secs;
                        let start_f64 = ch.start_secs as f64;
                        let thumb_opt = ch.thumbnail_url.or_else(|| fallback_thumb.clone());
                        let vid_share = active_vid.clone();

                        let thumb_el = view()
                            .w(px(80.0))
                            .h(px(45.0))
                            .rounded_md()
                            .overflow_hidden()
                            .flex_shrink_0()
                            .relative()
                            .bg(move || {
                                theme()
                                    .color("video-stage")
                                    .unwrap_or_else(|| AdaptiveColor::from(black()))
                            })
                            .child(match thumb_opt {
                                Some(url) if !url.trim().is_empty() => image(url)
                                    .w_full()
                                    .h_full()
                                    .object_fit(ResizeMode::Cover)
                                    .into_element(),
                                _ => view()
                                    .w_full()
                                    .h_full()
                                    .items_center()
                                    .justify_center()
                                    .child(icon_svg(
                                        IconId::Chapters,
                                        palette_fn,
                                        "hud-muted",
                                        16.0,
                                    ))
                                    .into_element(),
                            });

                        col = col.child(
                            view()
                                .w_full()
                                .p(px(6.0))
                                .rounded_lg()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .bg(move || {
                                    if active_ch.get() == Some(idx) {
                                        theme().accent
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .hover(|s| s.bg(move || theme().accent))
                                .child(
                                    button()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .on_press(move || store.seek_to(start_f64))
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(thumb_el)
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .gap_1()
                                                .items_start()
                                                .child(
                                                    text(ch.title)
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .number_of_lines(2u32)
                                                        .text_color(move || {
                                                            theme().card_foreground
                                                        }),
                                                )
                                                .child(
                                                    view()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(ui_timestamp_pill(format_duration(
                                                            start_u64,
                                                        )))
                                                        .child(when(
                                                            move || active_ch.get() == Some(idx),
                                                            || ui_badge("Now", BadgeTone::Success),
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .child(ui_borderless_icon_tooltip_button(
                                            IconId::Share,
                                            "Copy chapter timestamp link",
                                            || false,
                                            false,
                                            palette_fn,
                                            move || {
                                                store.copy_share_url(&vid_share, Some(start_u64))
                                            },
                                        ))
                                        .child(ui_borderless_icon_tooltip_button(
                                            IconId::Repeat,
                                            "Loop from this chapter",
                                            || false,
                                            false,
                                            palette_fn,
                                            move || {
                                                store.seek_to(start_f64);
                                                store.set_ab_loop_point_a();
                                            },
                                        )),
                                ),
                        );
                    }
                }
                col.into_element()
            }
            ModernInVideoTab::Transcript => {
                let query = store.transcript_search.get().trim().to_ascii_lowercase();
                let cues = store.transcript_cues.get();
                let active_cue = ui_state.active_cue;
                let mut col = view().gap_2().child(ui_input(
                    store.transcript_search,
                    "Search transcript cues...".to_owned(),
                    |_| {},
                ));
                if cues.is_empty() {
                    col = col.child(
                        text("No published caption transcript found for this video.")
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    );
                }
                for (idx, cue) in cues.into_iter().enumerate() {
                    if !query.is_empty() && !cue.text.to_ascii_lowercase().contains(&query) {
                        continue;
                    }
                    let start = cue.start_secs;
                    col = col.child(
                        button()
                            .on_press(move || store.seek_to(start))
                            .flex_row()
                            .items_start()
                            .gap_2()
                            .w_full()
                            .p_2()
                            .rounded_lg()
                            .bg(move || {
                                if active_cue.get() == Some(idx) {
                                    theme().accent
                                } else {
                                    AdaptiveColor::TRANSPARENT
                                }
                            })
                            .hover(|s| s.bg(move || theme().accent))
                            .child(ui_timestamp_pill(format_duration(start as u64)))
                            .child(
                                text(cue.text)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_xs()
                                    .text_color(move || theme().card_foreground),
                            ),
                    );
                }
                col.into_element()
            }
            ModernInVideoTab::Notes => {
                let notes: Vec<_> = store
                    .study_notes
                    .get()
                    .into_iter()
                    .filter(|n| n.video_id == active_vid)
                    .collect();
                let editing_id = ui_state.editing_note_id.get();

                let mut col = view()
                    .gap_2()
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                text("Timestamped Study Notes")
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().card_foreground),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(ui_button(
                                        "Copy MD",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.copy_all_study_notes_markdown(),
                                    ))
                                    .child(ui_soft_pill_button("Export .md", move || {
                                        store.export_study_notes_markdown();
                                    })),
                            ),
                    )
                    .child(dynamic(move || {
                        store.notes_export_status.get().map(|status| {
                            text(status)
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                        })
                    }))
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(
                                ui_input(
                                    store.study_note_draft,
                                    "Add note at current timestamp...".to_owned(),
                                    move |_| store.add_study_note(),
                                )
                                .flex_1()
                                .min_w(px(140.0)),
                            )
                            .child(ui_solid_pill_button("Save", true, move || {
                                store.add_study_note();
                            }))
                            .child(ui_button(
                                "+ Snapshot Note",
                                ButtonVariant::Secondary,
                                ControlSize::Xs,
                                move || store.add_study_note_with_snapshot(),
                            )),
                    );

                for note in notes {
                    let ts = note.timestamp_secs as f64;
                    let nid = note.id.clone();
                    let is_editing = editing_id.as_deref() == Some(nid.as_str());
                    if is_editing {
                        let nid_save = nid.clone();
                        let nid_enter = nid.clone();
                        col = col.child(
                            view()
                                .p_2()
                                .gap_2()
                                .rounded_lg()
                                .border_1()
                                .border_color(move || theme().primary)
                                .bg(move || theme().background)
                                .child(ui_input(
                                    ui_state.editing_note_draft,
                                    "Edit study note...".to_owned(),
                                    move |val| {
                                        store.update_study_note(&nid_enter, val.to_owned());
                                        ui_state.editing_note_id.set(None);
                                    },
                                ))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_end()
                                        .gap_1()
                                        .child(ui_button(
                                            "Cancel",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || ui_state.editing_note_id.set(None),
                                        ))
                                        .child(ui_button(
                                            "Save Edit",
                                            ButtonVariant::Primary,
                                            ControlSize::Xs,
                                            move || {
                                                let next =
                                                    ui_state.editing_note_draft.get_untracked();
                                                store.update_study_note(&nid_save, next);
                                                ui_state.editing_note_id.set(None);
                                            },
                                        )),
                                ),
                        );
                    } else {
                        let nid_edit = nid.clone();
                        let body_edit = note.body.clone();
                        let nid_del = nid;
                        col = col.child(
                            view()
                                .p_2()
                                .gap_2()
                                .rounded_lg()
                                .bg(move || theme().secondary)
                                .child(
                                    view()
                                        .flex_row()
                                        .items_start()
                                        .gap_2()
                                        .child(button().on_press(move || store.seek_to(ts)).child(
                                            ui_timestamp_pill(format_duration(note.timestamp_secs)),
                                        ))
                                        .child(
                                            text(note.body)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .selectable(true)
                                                .text_xs()
                                                .text_color(move || theme().secondary_foreground),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_end()
                                        .gap_1()
                                        .child(ui_button(
                                            "Edit",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || {
                                                ui_state.editing_note_draft.set(body_edit.clone());
                                                ui_state
                                                    .editing_note_id
                                                    .set(Some(nid_edit.clone()));
                                            },
                                        ))
                                        .child(ui_button(
                                            "Delete",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.delete_study_note(&nid_del),
                                        )),
                                ),
                        );
                    }
                }
                col.into_element()
            }
            ModernInVideoTab::LiveChat => {
                let msgs = store.live_chat.get();
                let loading = store.live_chat_loading.get();
                let has_more = store.live_chat_continuation.get().is_some();
                let mut col = view().gap_2().child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(ui_pill_toggle(
                                    "Live",
                                    move || {
                                        if store.live_chat_mode.get() == LiveChatMode::Live {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || store.refresh_live_chat(LiveChatMode::Live),
                                ))
                                .child(ui_pill_toggle(
                                    "VOD Replay",
                                    move || {
                                        if store.live_chat_mode.get() == LiveChatMode::Replay {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || store.refresh_live_chat(LiveChatMode::Replay),
                                )),
                        )
                        .child(ui_button(
                            if loading { "Loading..." } else { "Refresh" },
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                let mode = store.live_chat_mode.get_untracked();
                                store.refresh_live_chat(mode);
                            },
                        )),
                );

                if msgs.is_empty() {
                    col = col.child(
                        text(if loading {
                            "Fetching live chat messages..."
                        } else {
                            "No live chat messages loaded. Press Refresh for active streams or replays."
                        })
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                    );
                } else {
                    for msg in msgs {
                        let has_highlight = msg.highlight_badge.is_some();
                        let ts_el = match msg.video_offset_secs {
                            Some(offset) => button()
                                .on_press(move || store.seek_to(offset as f64))
                                .child(ui_timestamp_pill(msg.timestamp_label.clone()))
                                .into_element(),
                            None => text(msg.timestamp_label.clone())
                                .text_xs()
                                .tabular_nums()
                                .text_color(move || theme().muted_foreground)
                                .into_element(),
                        };
                        col = col.child(
                            view()
                                .p_2()
                                .gap_1()
                                .rounded_lg()
                                .bg(move || {
                                    if has_highlight {
                                        theme().accent
                                    } else {
                                        theme().background
                                    }
                                })
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            text(msg.author)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            msg.is_owner
                                                .then(|| ui_badge("Owner", BadgeTone::Primary)),
                                        )
                                        .child(
                                            msg.is_moderator
                                                .then(|| ui_badge("Mod", BadgeTone::Success)),
                                        )
                                        .child(
                                            msg.highlight_badge
                                                .map(|b| ui_badge(b, BadgeTone::Warning)),
                                        )
                                        .child(ts_el),
                                )
                                .child(
                                    text(msg.text)
                                        .selectable(true)
                                        .text_xs()
                                        .text_color(move || theme().foreground),
                                ),
                        );
                    }
                }

                if has_more {
                    col = col.child(ui_soft_pill_button(
                        if loading {
                            "Loading More Chat..."
                        } else {
                            "Load More Chat"
                        },
                        move || store.load_more_live_chat(),
                    ));
                }
                col.into_element()
            }
            ModernInVideoTab::Comments => render_cinema_modern_comments(
                store,
                prefs.hide_comment_likes,
                prefs.hide_comment_avatars,
                ui_state,
            )
            .into_element(),
        };

        view()
            .w_full()
            .rounded_xl()
            .overflow_hidden()
            .border_1()
            .border_color(move || theme().border)
            .bg(move || theme().card)
            .child(
                view()
                    .w_full()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .gap_2()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                text(move || store.tr("drawer.in_this_video"))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .number_of_lines(1u32)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().card_foreground),
                            )
                            .child(ui_borderless_icon_tooltip_button(
                                IconId::CloseSmall,
                                "Collapse panel",
                                || false,
                                false,
                                palette_fn,
                                move || ui_state.in_video_card_open.set(false),
                            )),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(
                                show_chapters
                                    .then(|| tab_btn("Chapters", ModernInVideoTab::Chapters)),
                            )
                            .child(tab_btn("Transcript", ModernInVideoTab::Transcript))
                            .child(tab_btn("Notes", ModernInVideoTab::Notes))
                            .child(show_chat.then(|| tab_btn("Chat", ModernInVideoTab::LiveChat)))
                            .child(
                                show_comments
                                    .then(|| tab_btn("Comments", ModernInVideoTab::Comments)),
                            ),
                    ),
            )
            .child(
                scroll()
                    .w_full()
                    .max_h(px(360.0))
                    .child(view().w_full().pl_3().pr(px(16.0)).pb_3().child(body)),
            )
    };

    view()
        .w_full()
        .h_full()
        .bg(move || theme().background)
        .child(
            scroll().flex_1().child(
                view()
                    .w_full()
                    .p_3()
                    .gap_3()
                    .child(in_video_section)
                    .child(render_modern_queue_card(store, &active_vid, ui_state))
                    .child(
                        (!prefs.hide_recommendations && !focus_on)
                            .then(|| render_modern_related_section(store, video, prefs, ui_state)),
                    ),
            ),
        )
}

/// Collapsible Playlist / Watch Queue card (`v1_005s` expanded numbered list vs `v1_025s`
/// compact `Next: ...` summary bar).
fn render_modern_queue_card(
    store: AppStore,
    active_vid: &ecclesia_tube_core::VideoId,
    ui_state: WatchUiState,
) -> View {
    let palette_fn = move || store.current_palette();
    let items = store.watch_queue.get();
    let expanded = ui_state.queue_card_expanded.get();
    let total = items.len();
    let next_title = items
        .iter()
        .position(|v| &v.id == active_vid)
        .and_then(|idx| items.get(idx + 1))
        .or_else(|| items.iter().find(|v| &v.id != active_vid))
        .map(|v| v.title.clone());

    if !expanded {
        let headline = match next_title {
            Some(t) => format!("{} {t}", store.tr("drawer.next_prefix")),
            None => "Watch Queue".to_owned(),
        };
        let sub = if total == 0 {
            "Empty queue (add videos from Up Next)".to_owned()
        } else {
            format!("Watch Queue - {total} items")
        };
        return view().w_full().child(
            button()
                .on_press(move || ui_state.queue_card_expanded.set(true))
                .w_full()
                .p_3()
                .rounded_xl()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().card)
                .hover(|s| s.bg(move || theme().accent))
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .items_start()
                        .gap_1()
                        .child(
                            text(headline)
                                .w_full()
                                .truncate()
                                .number_of_lines(1u32)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text(sub)
                                .text_xs()
                                .tabular_nums()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(icon_svg(
                    IconId::ChevronDown,
                    palette_fn,
                    "foreground",
                    16.0,
                )),
        );
    }

    let mut list = view().gap_1();
    if items.is_empty() {
        list = list.child(
            text("Watch Queue is empty. Add videos from any card or Related list.")
                .text_xs()
                .text_color(move || theme().muted_foreground),
        );
    } else {
        for (idx, item) in items.into_iter().enumerate() {
            let is_current = &item.id == active_vid;
            let play_v = item.clone();
            let thumb = item.thumbnail_url.clone();
            let num_label = if is_current {
                ">".to_owned()
            } else {
                (idx + 1).to_string()
            };
            list = list.child(
                view()
                    .w_full()
                    .p(px(6.0))
                    .rounded_lg()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .bg(move || {
                        if is_current {
                            theme().accent
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                    .hover(|s| s.bg(move || theme().accent))
                    .child(
                        text(num_label)
                            .w(px(18.0))
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                    )
                    .child(
                        button()
                            .flex_1()
                            .min_w(px(0.0))
                            .on_press(move || store.open_watch(play_v.clone()))
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                view()
                                    .w(px(64.0))
                                    .h(px(36.0))
                                    .rounded_sm()
                                    .overflow_hidden()
                                    .flex_shrink_0()
                                    .bg(move || {
                                        theme()
                                            .color("video-stage")
                                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                                    })
                                    .child(thumb.filter(|u| !u.trim().is_empty()).map(|url| {
                                        image(url).w_full().h_full().object_fit(ResizeMode::Cover)
                                    })),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .items_start()
                                    .child(
                                        text(item.title)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .number_of_lines(2u32)
                                            .text_color(move || theme().card_foreground),
                                    )
                                    .child(
                                        text(item.channel_name)
                                            .w_full()
                                            .truncate()
                                            .number_of_lines(1u32)
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    ),
                            ),
                    )
                    .child(ui_borderless_icon_tooltip_button(
                        IconId::CloseSmall,
                        "Remove from queue",
                        || false,
                        false,
                        palette_fn,
                        move || store.remove_from_queue(idx),
                    )),
            );
        }
    }

    view()
        .w_full()
        .rounded_xl()
        .overflow_hidden()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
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
                    view()
                        .child(
                            text("Watch Queue")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text(format!("{total} videos"))
                                .text_xs()
                                .tabular_nums()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(ui_borderless_icon_tooltip_button(
                            IconId::Shuffle,
                            "Shuffle queue",
                            move || store.queue_shuffle.get(),
                            false,
                            palette_fn,
                            move || store.set_queue_shuffle(!store.queue_shuffle.get_untracked()),
                        ))
                        .child(ui_borderless_icon_tooltip_button(
                            IconId::Repeat,
                            "Loop queue",
                            move || store.queue_loop.get(),
                            false,
                            palette_fn,
                            move || store.set_queue_loop(!store.queue_loop.get_untracked()),
                        ))
                        .child(ui_borderless_icon_tooltip_button(
                            IconId::CloseSmall,
                            "Collapse queue",
                            || false,
                            false,
                            palette_fn,
                            move || ui_state.queue_card_expanded.set(false),
                        )),
                ),
        )
        .child(
            scroll()
                .w_full()
                .max_h(px(280.0))
                .child(view().w_full().pl_3().pr(px(16.0)).pb_3().child(list)),
        )
}

/// Filterable Related recommendations stream (`All`, `From <Channel>`, `Related`) with
/// borderless `168 x 94 px` horizontal thumbnail cards.
fn render_modern_related_section(
    store: AppStore,
    video: &ecclesia_tube_core::VideoDetails,
    prefs: WatchDrawerPrefs,
    ui_state: WatchUiState,
) -> View {
    let palette_fn = move || store.current_palette();
    let cur_filter = ui_state.related_filter.get();
    let active_channel_id = &video.summary.channel_id;
    let from_channel_label = SharedString::from(format!(
        "{}: {}",
        store.tr("drawer.filter_from_channel"),
        video.summary.channel_name
    ));

    let filter_pill = move |label: SharedString, target: RelatedFilter| {
        if cur_filter == target {
            ui_solid_pill_button(label, false, move || ui_state.related_filter.set(target))
                .into_element()
        } else {
            ui_soft_pill_button(label, move || ui_state.related_filter.set(target)).into_element()
        }
    };

    let filtered: Vec<_> = video
        .related
        .iter()
        .filter(|rel| store.should_show_video(rel, FilterSurface::Recommendations))
        .filter(|rel| match cur_filter {
            RelatedFilter::All => true,
            RelatedFilter::FromChannel => &rel.channel_id == active_channel_id,
            RelatedFilter::Related => &rel.channel_id != active_channel_id,
        })
        .cloned()
        .collect();

    let mut list = view().gap_3();
    if filtered.is_empty() {
        list = list.child(
            text("No related videos match the current filter.")
                .text_xs()
                .text_color(move || theme().muted_foreground),
        );
    } else {
        for rel in filtered {
            let play_v = rel.clone();
            let next_v = rel.clone();
            let queue_v = rel.clone();
            let thumb_opt = rel.thumbnail_url.clone();
            let dur_label = if rel.is_live {
                Some("LIVE".to_owned())
            } else {
                rel.duration_secs.map(format_duration)
            };
            let views_label = (!prefs.hide_view_counts)
                .then_some(rel.view_count)
                .flatten()
                .map(|v| format!("{} views", format_compact_count(v)));

            let thumb = view()
                .w(px(168.0))
                .h(px(94.0))
                .rounded_lg()
                .overflow_hidden()
                .flex_shrink_0()
                .relative()
                .bg(move || {
                    theme()
                        .color("video-stage")
                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                })
                .child(match thumb_opt {
                    Some(url) if !url.trim().is_empty() => image(url)
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Cover)
                        .into_element(),
                    _ => view()
                        .w_full()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .child(icon_svg(IconId::Play, palette_fn, "hud-muted", 22.0))
                        .into_element(),
                })
                .child(dur_label.map(|dl| {
                    view()
                        .absolute()
                        .bottom_1()
                        .right_1()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded_sm()
                        .bg(move || {
                            theme()
                                .color("hud-scrim")
                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                                .opacity(0.88)
                        })
                        .child(
                            text(dl)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || {
                                    theme()
                                        .color("hud-foreground")
                                        .unwrap_or_else(|| theme().primary_foreground)
                                }),
                        )
                }));

            list = list.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_start()
                    .gap_2()
                    .child(
                        button()
                            .flex_1()
                            .min_w(px(0.0))
                            .on_press(move || store.open_watch(play_v.clone()))
                            .flex_row()
                            .items_start()
                            .gap_2()
                            .rounded_lg()
                            .hover(|s| s.opacity(0.92))
                            .child(thumb)
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .items_start()
                                    .gap_1()
                                    .child(
                                        text(rel.title)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .number_of_lines(2u32)
                                            .text_color(move || theme().foreground),
                                    )
                                    .child((!prefs.hide_uploader_names).then(|| {
                                        text(rel.channel_name)
                                            .w_full()
                                            .truncate()
                                            .number_of_lines(1u32)
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground)
                                    }))
                                    .child(views_label.map(|vl| {
                                        text(vl)
                                            .text_xs()
                                            .tabular_nums()
                                            .text_color(move || theme().muted_foreground)
                                    })),
                            ),
                    )
                    .child(
                        view()
                            .gap_1()
                            .child(ui_borderless_icon_tooltip_button(
                                IconId::PlayNext,
                                "Play next",
                                || false,
                                false,
                                palette_fn,
                                move || store.play_next_insert(next_v.clone()),
                            ))
                            .child(ui_borderless_icon_tooltip_button(
                                IconId::Queue,
                                "Add to Watch Queue",
                                || false,
                                false,
                                palette_fn,
                                move || store.enqueue_video(queue_v.clone()),
                            )),
                    ),
            );
        }
    }

    view()
        .w_full()
        .gap_3()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(filter_pill(
                    store.tr("drawer.filter_all"),
                    RelatedFilter::All,
                ))
                .child(
                    (!prefs.hide_uploader_names)
                        .then(|| filter_pill(from_channel_label, RelatedFilter::FromChannel)),
                )
                .child(filter_pill(
                    store.tr("drawer.related"),
                    RelatedFilter::Related,
                )),
        )
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_deduplicated_timestamps_from_comments_and_descriptions() {
        let sample = "Check 0:45 for setup, 12:30 for benchmarks, 1:05:10 for summary, ignore 99:99 and v1:20 and repeat 0:45.";
        let parsed = extract_timestamps_from_text(sample);
        assert_eq!(
            parsed,
            vec![
                ("0:45".to_owned(), 45),
                ("12:30".to_owned(), 750),
                ("1:05:10".to_owned(), 3910),
            ]
        );
    }

    #[test]
    fn extracts_hashtags_and_downsamples_heatmap() {
        let tags = extract_hashtags_from_text("Learning #Rust and #SystemsProgramming, #rust!");
        assert_eq!(
            tags,
            vec!["Rust".to_owned(), "SystemsProgramming".to_owned()]
        );

        let buckets: Vec<HeatmapBucket> = (0..100)
            .map(|i| HeatmapBucket {
                start_secs: i as f64,
                duration_secs: 1.0,
                intensity: if i == 50 { 1.0 } else { 0.25 },
            })
            .collect();
        let bars = downsample_heatmap(&buckets, 20);
        assert_eq!(bars.len(), 20);
        assert!((bars[10] - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn center_tools_layout_adapts_across_wide_medium_and_narrow_widths() {
        let all = enabled_center_tools(EnhancementBarControls::all_enabled());
        assert_eq!(all.len(), 20);
        let defaults = enabled_center_tools(EnhancementBarControls::default());
        assert_eq!(defaults.len(), 9);

        assert_eq!(
            compute_center_tools_layout(9, 1280.0, 260.0, 260.0, 22.5),
            CenterToolsLayout::AllInline
        );
        assert!(matches!(
            compute_center_tools_layout(15, 860.0, 240.0, 250.0, 22.5),
            CenterToolsLayout::Partial { inline_count } if (2..15).contains(&inline_count)
        ));
        assert_eq!(
            compute_center_tools_layout(15, 520.0, 210.0, 240.0, 22.5),
            CenterToolsLayout::CompactDrawer
        );
    }
}
