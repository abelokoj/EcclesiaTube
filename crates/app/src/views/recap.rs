//! 100% local, privacy-preserving Visual Year in Review (Recap) story replay view.
//!
//! Renders an 8-slide dark-cinema story deck computed strictly on-device from local SQLite
//! watch history and local media playback sessions, with clickable story progress segments,
//! period switching, interactive channel and media playback links, and self-contained HTML
//! poster or Markdown export.

use std::path::Path;

use ecclesia_tube_core::{
    ChannelId, PlaybackSourceKind, RecapChannelRank, RecapPeriod, RecapVideoRank, VideoId,
    YearRecapSummary, format_recap_duration,
};
use nsh_base::{button, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::state::{AppRoute, AppStore};
use crate::state_media_hub::RECAP_SLIDE_COUNT;
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, ui_badge, ui_button, ui_pill_toggle,
};
use crate::ui::icons::{IconId, icon_svg, icon_svg_tinted, ui_icon};
use crate::ui::motion::{MOTION_FAST_MS, MOTION_INSTANT_MS, PRESS_SCALE};
use crate::ui::theme::adaptive_color_from_hex;

/// Primary high-contrast ink used across dark-cinema Recap story slides in both Light and Dark themes.
const INK_PRIMARY: &str = "#f8fafc";
/// Secondary legible ink for subtitles and metadata on dark-cinema Recap story slides.
const INK_MUTED: &str = "#cbd5e1";
/// Tertiary subtle ink for axis ticks and captions on dark-cinema Recap story slides.
const INK_SUBTLE: &str = "#94a3b8";
/// Pure white hex for translucent glass panels and highlight borders.
const GLASS_WHITE: &str = "#ffffff";

/// Abbreviated calendar month labels (`0` = Jan .. `11` = Dec).
const MONTH_LABELS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Curated jewel palette for monogram avatar circles when a remote avatar URL is absent.
const MONOGRAM_PALETTE: [&str; 8] = [
    "#2563eb", "#0d9488", "#7c3aed", "#d97706", "#e11d48", "#0284c7", "#059669", "#4f46e5",
];

/// Curated jewel accent colors for topic keyword tag chips on Slide 6.
const TOPIC_CHIP_COLORS: [&str; 6] = [
    "#38bdf8", "#34d399", "#a78bfa", "#fbbf24", "#f472b6", "#2dd4bf",
];

/// Visual palette and section label for one dark-cinema Recap story slide.
#[derive(Clone, Copy)]
struct SlideVisual {
    tag: &'static str,
    title: &'static str,
    bg_from: &'static str,
    bg_via: &'static str,
    bg_to: &'static str,
    accent: &'static str,
}

const SLIDE_VISUALS: [SlideVisual; RECAP_SLIDE_COUNT] = [
    SlideVisual {
        tag: "COVER",
        title: "Cover Hero",
        bg_from: "#0b1120",
        bg_via: "#172554",
        bg_to: "#0f2a3d",
        accent: "#38bdf8",
    },
    SlideVisual {
        tag: "TIME & STREAKS",
        title: "Hours, Active Days & Streak",
        bg_from: "#071713",
        bg_via: "#0d332a",
        bg_to: "#0b1f2e",
        accent: "#34d399",
    },
    SlideVisual {
        tag: "LISTENING RHYTHM",
        title: "Rhythm & Listener Persona",
        bg_from: "#120e24",
        bg_via: "#241752",
        bg_to: "#111c3a",
        accent: "#a78bfa",
    },
    SlideVisual {
        tag: "#1 SPOTLIGHT",
        title: "#1 Creator Spotlight",
        bg_from: "#1c0d18",
        bg_via: "#3b1328",
        bg_to: "#291614",
        accent: "#fbbf24",
    },
    SlideVisual {
        tag: "TOP CREATORS",
        title: "Top 5 Creators & Artists",
        bg_from: "#071a20",
        bg_via: "#0e3240",
        bg_to: "#101d38",
        accent: "#2dd4bf",
    },
    SlideVisual {
        tag: "MOST REPLAYED",
        title: "Top 5 Videos & Local Tracks",
        bg_from: "#190f24",
        bg_via: "#321747",
        bg_to: "#1d1438",
        accent: "#f472b6",
    },
    SlideVisual {
        tag: "MEDIA MIX & TOPICS",
        title: "Online vs Local & Top Topics",
        bg_from: "#0d1526",
        bg_via: "#1c2647",
        bg_to: "#132a33",
        accent: "#60a5fa",
    },
    SlideVisual {
        tag: "SUMMARY POSTER",
        title: "Complete Summary Poster",
        bg_from: "#090d16",
        bg_via: "#1e1b4b",
        bg_to: "#0f2a33",
        accent: "#38bdf8",
    },
];

/// Renders Ecclesia Tube's 100% local, privacy-preserving Visual Year in Review (Recap)
/// story replay view with period switching, an 8-slide dark-cinema replay stage, interactive
/// playback/channel links, and HTML/Markdown poster export.
pub(crate) fn recap_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    scroll().flex_1().child(
        view()
            .w_full()
            .px_5()
            .pt_2()
            .pb_5()
            .gap_5()
            // 1. Top Control Bar: Title, Privacy Badge, Period Switcher Pills, and Actions
            .child(render_top_control_bar(store, palette_fn, icon_mode_fn))
            // 2. Centered Cinematic Story Replay Stage (max_w = 860 px)
            .child(
                view().w_full().items_center().child(
                    view()
                        .w_full()
                        .max_w(px(860.0))
                        .gap_4()
                        .child(dynamic(move || {
                            let summary = store.recap_summary.get();
                            if is_recap_empty(&summary) {
                                return render_empty_state(store, &summary, palette_fn)
                                    .into_element();
                            }

                            let slide_idx = store
                                .recap_slide_index
                                .get()
                                .min(RECAP_SLIDE_COUNT.saturating_sub(1));
                            let visual = SLIDE_VISUALS[slide_idx];

                            view()
                                .w_full()
                                .gap_4()
                                .child(render_story_stage(store, &summary, slide_idx, visual))
                                .child(render_bottom_controls(store, slide_idx))
                                .into_element()
                        })),
                ),
            ),
    )
}

fn is_recap_empty(summary: &YearRecapSummary) -> bool {
    summary.total_watch_secs == 0
        && summary.total_videos_watched == 0
        && summary.total_local_media_plays == 0
}

/// Renders the Top Control Bar with title, "100% Private Local Recap" badge, action buttons,
/// and calendar-year / rolling-window period switcher pills.
fn render_top_control_bar(
    store: AppStore,
    palette_fn: impl Fn() -> crate::ui::theme::ThemePalette + Copy + 'static,
    icon_mode_fn: impl Fn() -> ecclesia_tube_core::IconColorMode + Copy + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .gap_3()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    view()
                        .gap_1()
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(ui_icon(
                                    IconId::Sparkle,
                                    palette_fn,
                                    icon_mode_fn,
                                    "primary",
                                    || 20.0,
                                ))
                                .child(
                                    text("Year in Review")
                                        .role(AccessibilityRole::Header)
                                        .text_xl()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(move || theme().foreground),
                                )
                                .child(ui_badge("100% Private Local Recap", BadgeTone::Success)),
                        )
                        .child(
                            text("Computed strictly on your device from local SQLite watch history and local media sessions. Zero telemetry or cloud tracking.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(ui_button(
                            move || {
                                if store.recap_auto_play.get() {
                                    SharedString::from("Pause")
                                } else {
                                    SharedString::from("Auto-Play")
                                }
                            },
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.recap_toggle_autoplay(),
                        ))
                        .child(ui_button(
                            "Export HTML Poster",
                            ButtonVariant::Primary,
                            ControlSize::Sm,
                            move || store.export_recap_poster(true),
                        ))
                        .child(ui_button(
                            "Export Markdown",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || store.export_recap_poster(false),
                        ))
                        .child(ui_button(
                            "History",
                            ButtonVariant::Ghost,
                            ControlSize::Sm,
                            move || store.navigate(AppRoute::History),
                        )),
                ),
        )
        // Period switcher pills
        .child(dynamic(move || {
            let years = store.recap_available_years.get();
            let mut row = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    text("Period:")
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                );

            for year in years {
                row = row.child(ui_pill_toggle(
                    SharedString::from(year.to_string()),
                    move || {
                        if store.recap_period.get() == RecapPeriod::Year(year) {
                            PillState::Selected
                        } else {
                            PillState::Inactive
                        }
                    },
                    move || store.set_recap_period(RecapPeriod::Year(year)),
                ));
            }

            row = row
                .child(ui_pill_toggle(
                    "Last 30 Days",
                    move || {
                        if store.recap_period.get() == RecapPeriod::Last30Days {
                            PillState::Selected
                        } else {
                            PillState::Inactive
                        }
                    },
                    move || store.set_recap_period(RecapPeriod::Last30Days),
                ))
                .child(ui_pill_toggle(
                    "All Time",
                    move || {
                        if store.recap_period.get() == RecapPeriod::AllTime {
                            PillState::Selected
                        } else {
                            PillState::Inactive
                        }
                    },
                    move || store.set_recap_period(RecapPeriod::AllTime),
                ));

            row
        }))
}

/// Renders the welcoming Empty History State card when no watch or local media activity exists
/// for the selected period.
fn render_empty_state(
    store: AppStore,
    summary: &YearRecapSummary,
    palette_fn: impl Fn() -> crate::ui::theme::ThemePalette + Copy + 'static,
) -> View {
    let period_label = summary.period_label.clone();
    let is_filtered_period = summary.period != RecapPeriod::AllTime;

    view()
        .w_full()
        .rounded_2xl()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .p_8()
        .items_center()
        .justify_center()
        .gap_4()
        .child(
            view()
                .w(px(64.0))
                .h(px(64.0))
                .rounded_full()
                .bg(move || theme().muted)
                .items_center()
                .justify_center()
                .child(icon_svg(IconId::BarChart, palette_fn, "primary", 30.0)),
        )
        .child(
            text(if is_filtered_period {
                format!("No playback recorded for {period_label} yet")
            } else {
                "Your Visual Year in Review is ready to begin".to_owned()
            })
            .text_xl()
            .font_weight(FontWeight::BOLD)
            .text_center()
            .text_color(move || theme().card_foreground),
        )
        .child(
            text("Year in Review populates automatically and 100% privately on your device as you watch online videos or play local music and video files. Nothing is ever sent to any server.")
                .max_w(px(540.0))
                .text_sm()
                .text_center()
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap_2()
                .pt(px(4.0))
                .child(ui_button(
                    "Open Subscriptions",
                    ButtonVariant::Primary,
                    ControlSize::Md,
                    move || store.navigate(AppRoute::Subscriptions),
                ))
                .child(ui_button(
                    "Open Local Media",
                    ButtonVariant::Secondary,
                    ControlSize::Md,
                    move || store.navigate(AppRoute::LocalMedia),
                ))
                .child(is_filtered_period.then(|| {
                    ui_button(
                        "Switch to All Time",
                        ButtonVariant::Outline,
                        ControlSize::Md,
                        move || store.set_recap_period(RecapPeriod::AllTime),
                    )
                })),
        )
}

/// Renders the main dark-cinema Story Replay card with the 8-segment clickable progress bar,
/// slide header strip, and active slide content (`0..8`).
fn render_story_stage(
    store: AppStore,
    summary: &YearRecapSummary,
    slide_idx: usize,
    visual: SlideVisual,
) -> View {
    let slide_body: AnyElement = match slide_idx {
        0 => render_slide_0_cover(summary, visual).into_element(),
        1 => render_slide_1_metrics(summary, visual).into_element(),
        2 => render_slide_2_rhythm(summary, visual).into_element(),
        3 => render_slide_3_top_creator(store, summary, visual).into_element(),
        4 => render_slide_4_top_creators_list(store, summary, visual).into_element(),
        5 => render_slide_5_top_media(store, summary, visual).into_element(),
        6 => render_slide_6_breakdown_topics(summary, visual).into_element(),
        _ => render_slide_7_poster(store, summary, visual).into_element(),
    };

    view()
        .w_full()
        .min_h(px(548.0))
        .rounded_3xl()
        .overflow_hidden()
        .border_1()
        .border_color(adaptive_color_from_hex(visual.accent, 0.34))
        .bg(adaptive_color_from_hex(visual.bg_from, 1.0))
        .bg_linear_to_br()
        .gradient_from(adaptive_color_from_hex(visual.bg_from, 1.0))
        .gradient_via(adaptive_color_from_hex(visual.bg_via, 1.0))
        .gradient_to(adaptive_color_from_hex(visual.bg_to, 1.0))
        .shadow_2xl()
        .p_6()
        .gap_5()
        // 8-Segment Clickable Story Progress Bar
        .child(render_story_progress_bar(store, slide_idx, visual.accent))
        // Compact Cinema Slide Header Strip
        .child(
            view()
                .w_full()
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
                        .px_3()
                        .py(px(4.0))
                        .rounded_full()
                        .bg(adaptive_color_from_hex(visual.accent, 0.16))
                        .border_1()
                        .border_color(adaptive_color_from_hex(visual.accent, 0.38))
                        .child(
                            text(format!(
                                "{:02} / {:02}  |  {}",
                                slide_idx + 1,
                                RECAP_SLIDE_COUNT,
                                visual.tag
                            ))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .tabular_nums()
                            .text_color(adaptive_color_from_hex(visual.accent, 1.0)),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(when(
                            move || store.recap_auto_play.get(),
                            move || {
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py(px(3.0))
                                    .rounded_full()
                                    .bg(adaptive_color_from_hex(GLASS_WHITE, 0.10))
                                    .child(
                                        view()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(adaptive_color_from_hex(visual.accent, 1.0)),
                                    )
                                    .child(
                                        text("Auto-Play")
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                                    )
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .px_3()
                                .py(px(4.0))
                                .rounded_full()
                                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.08))
                                .border_1()
                                .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.14))
                                .child(icon_svg_tinted(IconId::Shield, visual.accent, 13.0))
                                .child(
                                    text(summary.period_label.clone())
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                                ),
                        ),
                ),
        )
        // Active Story Slide Content
        .child(view().flex_1().w_full().justify_center().child(slide_body))
}

/// Renders the 8-segment clickable story progress bar along the top edge of the stage.
fn render_story_progress_bar(store: AppStore, active_idx: usize, accent_hex: &str) -> View {
    let mut bar = view().w_full().flex_row().items_center().gap(px(6.0));
    for (idx, visual) in SLIDE_VISUALS.iter().enumerate() {
        let is_active = idx == active_idx;
        let is_completed = idx < active_idx;
        let seg_title = visual.title;
        let fill_color = if is_active {
            adaptive_color_from_hex(GLASS_WHITE, 1.0)
        } else if is_completed {
            adaptive_color_from_hex(accent_hex, 0.92)
        } else {
            adaptive_color_from_hex(GLASS_WHITE, 0.22)
        };
        let hover_color = if is_active {
            adaptive_color_from_hex(GLASS_WHITE, 1.0)
        } else {
            adaptive_color_from_hex(accent_hex, 0.78)
        };

        bar = bar.child(
            button()
                .flex_1()
                .h(px(16.0))
                .justify_center()
                .accessibility_label(format!(
                    "Slide {} of {}: {seg_title}",
                    idx + 1,
                    RECAP_SLIDE_COUNT
                ))
                .on_press(move || store.recap_jump_slide(idx))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(
                    view()
                        .w_full()
                        .h(px(if is_active { 5.5 } else { 4.5 }))
                        .rounded_full()
                        .bg(fill_color)
                        .transition_colors()
                        .duration(MOTION_FAST_MS)
                        .hover(move |s| s.bg(hover_color)),
                ),
        );
    }
    bar
}

/// Slide 0: Cover Hero.
fn render_slide_0_cover(s: &YearRecapSummary, visual: SlideVisual) -> View {
    let total_plays = s
        .total_videos_watched
        .saturating_add(s.total_local_media_plays);
    view()
        .w_full()
        .items_center()
        .justify_center()
        .gap_5()
        .py_4()
        .child(
            view()
                .items_center()
                .gap_2()
                .child(
                    text("ECCLESIA TUBE PRIVATE YEAR IN REVIEW")
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(adaptive_color_from_hex(visual.accent, 0.95)),
                )
                .child(
                    text(format!("Your {} in Ecclesia Tube", s.period_label))
                        .text_3xl()
                        .font_weight(FontWeight::BOLD)
                        .text_center()
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                ),
        )
        .child(
            view()
                .items_center()
                .gap_1()
                .px_6()
                .py_4()
                .rounded_2xl()
                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.06))
                .border_1()
                .border_color(adaptive_color_from_hex(visual.accent, 0.30))
                .child(
                    text(format_recap_duration(s.total_watch_secs))
                        .text_size(px(62.0))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .tabular_nums()
                        .text_center()
                        .text_color(adaptive_color_from_hex(visual.accent, 1.0)),
                )
                .child(
                    text(format!(
                        "across {total_plays} total online videos and local media sessions"
                    ))
                    .text_sm()
                    .text_center()
                    .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        .child(
            view()
                .w_full()
                .grid()
                .grid_cols(3u16)
                .gap_3()
                .child(cinema_stat_card(
                    IconId::Play,
                    visual.accent,
                    "Online Videos",
                    s.total_videos_watched.to_string(),
                    "Watched on Watch stage".to_owned(),
                ))
                .child(cinema_stat_card(
                    IconId::HardDrive,
                    "#34d399",
                    "Local Media Plays",
                    s.total_local_media_plays.to_string(),
                    format!(
                        "{} local playback",
                        format_recap_duration(s.total_local_media_secs)
                    ),
                ))
                .child(cinema_stat_card(
                    IconId::Channels,
                    "#fbbf24",
                    "Unique Creators",
                    s.unique_channels_count.to_string(),
                    "Channels & local artists".to_owned(),
                )),
        )
}

/// Slide 1: Hours, Active Days & Streak.
fn render_slide_1_metrics(s: &YearRecapSummary, visual: SlideVisual) -> View {
    let total_hours = s.total_watch_secs as f64 / 3600.0;
    let avg_secs = if s.active_days_count > 0 {
        s.total_watch_secs / (s.active_days_count as u64)
    } else {
        s.total_watch_secs
    };
    let subtitle = if s.longest_streak_days >= 14 {
        "Extraordinary dedication! You built a lasting daily habit of learning and listening."
    } else if s.longest_streak_days >= 5 {
        "Strong momentum across your calendar, with focused sessions day after day."
    } else if s.active_days_count >= 3 {
        "Consistent, intentional time spent with the creators and tracks that matter to you."
    } else {
        "Every session counts in your distraction-free, private media library."
    };

    view()
        .w_full()
        .gap_5()
        .child(
            view()
                .gap_1()
                .child(
                    text("Hours, Active Days & Streak")
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text(subtitle)
                        .text_sm()
                        .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        .child(
            view()
                .w_full()
                .grid()
                .grid_cols(2u16)
                .gap_3()
                .child(cinema_big_metric_tile(
                    IconId::History,
                    visual.accent,
                    "Total Watch & Listen Time",
                    format_recap_duration(s.total_watch_secs),
                    format!("{total_hours:.1} total hours recorded locally"),
                ))
                .child(cinema_big_metric_tile(
                    IconId::BarChart,
                    "#38bdf8",
                    "Active Days",
                    format!("{} days", s.active_days_count),
                    format!(
                        "Peak month: {} ({})",
                        s.peak_month_name,
                        format_recap_duration(s.peak_month_secs)
                    ),
                ))
                .child(cinema_big_metric_tile(
                    IconId::Star,
                    "#fbbf24",
                    "Longest Daily Streak",
                    format!(
                        "{} {}",
                        s.longest_streak_days,
                        if s.longest_streak_days == 1 {
                            "day"
                        } else {
                            "days"
                        }
                    ),
                    "Consecutive calendar days with playback".to_owned(),
                ))
                .child(cinema_big_metric_tile(
                    IconId::Speed,
                    "#a78bfa",
                    "Average per Active Day",
                    format_recap_duration(avg_secs),
                    "Typical daily listening & viewing pace".to_owned(),
                )),
        )
}

/// Slide 2: Your Listening Rhythm & Persona (with 12-Month bar chart and 24-Hour rhythm strip).
fn render_slide_2_rhythm(s: &YearRecapSummary, visual: SlideVisual) -> View {
    let max_month_hours = s
        .monthly_hours
        .iter()
        .copied()
        .filter(|h| h.is_finite() && *h > 0.0)
        .fold(0.0_f32, f32::max);
    let peak_month_idx = if max_month_hours > 0.0 {
        s.monthly_hours
            .iter()
            .enumerate()
            .filter(|(_, h)| h.is_finite() && **h > 0.0)
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(idx, _)| idx)
    } else {
        None
    };

    let max_hour_count = s.hourly_distribution.iter().copied().max().unwrap_or(0);
    let peak_hour_idx = usize::from(s.peak_hour_of_day.min(23));

    // 12-Month visual vertical bar chart
    let mut month_bars = view()
        .w_full()
        .flex_row()
        .items_end()
        .gap(px(6.0))
        .pt(px(6.0));

    for (idx, &hours) in s.monthly_hours.iter().enumerate() {
        let safe_hours = if hours.is_finite() && hours > 0.0 {
            hours
        } else {
            0.0
        };
        let is_peak = peak_month_idx == Some(idx);
        let bar_h = if max_month_hours > 0.0 && safe_hours > 0.0 {
            ((safe_hours / max_month_hours) * 76.0).clamp(6.0, 76.0)
        } else {
            3.0
        };
        let bar_color = if is_peak {
            adaptive_color_from_hex("#fbbf24", 1.0)
        } else if safe_hours > 0.0 {
            adaptive_color_from_hex(visual.accent, 0.72)
        } else {
            adaptive_color_from_hex(GLASS_WHITE, 0.14)
        };
        let value_text = if safe_hours >= 10.0 {
            format!("{safe_hours:.0}h")
        } else if safe_hours >= 0.1 {
            format!("{safe_hours:.1}h")
        } else {
            String::new()
        };

        month_bars = month_bars.child(
            view()
                .flex_1()
                .items_center()
                .gap(px(4.0))
                .child(view().h(px(14.0)).justify_end().items_center().child(
                    (!value_text.is_empty()).then(|| {
                        text(value_text)
                            .text_size(px(10.0))
                            .font_weight(if is_peak {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .tabular_nums()
                            .text_color(adaptive_color_from_hex(
                                if is_peak { "#fbbf24" } else { INK_SUBTLE },
                                1.0,
                            ))
                    }),
                ))
                .child(
                    view()
                        .w_full()
                        .h(px(78.0))
                        .justify_end()
                        .items_center()
                        .child(view().w_full().h(px(bar_h)).rounded_sm().bg(bar_color)),
                )
                .child(
                    text(MONTH_LABELS[idx])
                        .text_size(px(10.5))
                        .font_weight(if is_peak {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(adaptive_color_from_hex(
                            if is_peak { INK_PRIMARY } else { INK_SUBTLE },
                            1.0,
                        )),
                ),
        );
    }

    // 24-Hour visual rhythm bar strip
    let mut hour_bars = view()
        .w_full()
        .flex_row()
        .items_end()
        .gap(px(3.0))
        .h(px(52.0));

    for (hour, &count) in s.hourly_distribution.iter().enumerate() {
        let is_peak_hour = hour == peak_hour_idx && count > 0;
        let bar_h = if max_hour_count > 0 && count > 0 {
            ((count as f32 / max_hour_count as f32) * 44.0).clamp(5.0, 44.0)
        } else {
            3.0
        };
        let bar_color = if is_peak_hour {
            adaptive_color_from_hex("#fbbf24", 1.0)
        } else if count > 0 {
            adaptive_color_from_hex("#38bdf8", 0.72)
        } else {
            adaptive_color_from_hex(GLASS_WHITE, 0.14)
        };

        hour_bars = hour_bars.child(
            view()
                .flex_1()
                .h_full()
                .justify_end()
                .child(view().w_full().h(px(bar_h)).rounded_xs().bg(bar_color)),
        );
    }

    view()
        .w_full()
        .gap_4()
        // Big Listener Persona Banner + Peak Hour badge
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .p_4()
                .rounded_2xl()
                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.08))
                .border_1()
                .border_color(adaptive_color_from_hex(visual.accent, 0.42))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(
                            view()
                                .w(px(46.0))
                                .h(px(46.0))
                                .rounded_full()
                                .bg(adaptive_color_from_hex(visual.accent, 0.22))
                                .items_center()
                                .justify_center()
                                .child(icon_svg_tinted(IconId::AudioOnly, visual.accent, 24.0)),
                        )
                        .child(
                            view()
                                .gap(px(2.0))
                                .child(
                                    text("YOUR LISTENER PERSONA")
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(adaptive_color_from_hex(visual.accent, 1.0)),
                                )
                                .child(
                                    text(s.listening_persona.clone())
                                        .text_2xl()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                                ),
                        ),
                )
                .child(
                    view()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .bg(adaptive_color_from_hex("#fbbf24", 0.16))
                        .border_1()
                        .border_color(adaptive_color_from_hex("#fbbf24", 0.36))
                        .items_end()
                        .child(
                            text("PEAK HOUR")
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(adaptive_color_from_hex("#fbbf24", 1.0)),
                        )
                        .child(
                            text(format!("{:02}:00 UTC", s.peak_hour_of_day))
                                .text_base()
                                .font_weight(FontWeight::BOLD)
                                .tabular_nums()
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        ),
                ),
        )
        // 12-Month Visual Vertical Bar Chart
        .child(
            view()
                .w_full()
                .p_4()
                .rounded_2xl()
                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.06))
                .border_1()
                .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.12))
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("12-Month Activity (Hours)")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        )
                        .child(
                            text(format!(
                                "Peak: {} ({})",
                                s.peak_month_name,
                                format_recap_duration(s.peak_month_secs)
                            ))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(adaptive_color_from_hex("#fbbf24", 1.0)),
                        ),
                )
                .child(month_bars),
        )
        // 24-Hour Visual Rhythm Bar Strip
        .child(
            view()
                .w_full()
                .p_4()
                .rounded_2xl()
                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.06))
                .border_1()
                .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.12))
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("24-Hour Rhythm Strip (UTC)")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        )
                        .child(
                            text(format!("Most active at {:02}:00 UTC", s.peak_hour_of_day))
                                .text_xs()
                                .tabular_nums()
                                .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                        ),
                )
                .child(hour_bars)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(axis_tick_label("00:00"))
                        .child(axis_tick_label("06:00"))
                        .child(axis_tick_label("12:00"))
                        .child(axis_tick_label("18:00"))
                        .child(axis_tick_label("23:00")),
                ),
        )
}

/// Slide 3: #1 Top Creator / Artist Spotlight.
fn render_slide_3_top_creator(store: AppStore, s: &YearRecapSummary, visual: SlideVisual) -> View {
    let Some(top) = s.top_channels.first() else {
        return render_slide_fallback(
            IconId::Channels,
            visual.accent,
            "No Creator Spotlight Yet",
            "Watch online videos or play tagged local music and videos to reveal your #1 creator.",
        );
    };

    let hours = top.total_secs as f64 / 3600.0;
    let openable_channel = parse_online_channel_id(&top.channel_id);
    let cname_for_click = top.channel_name.clone();

    view()
        .w_full()
        .items_center()
        .justify_center()
        .gap_5()
        .py_3()
        .child(
            text("YOUR #1 TOP CREATOR / ARTIST")
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(adaptive_color_from_hex(visual.accent, 1.0)),
        )
        // Hero 96 px Circular Portrait (real avatar ImageSrc or vibrant monogram circle fallback)
        .child(render_creator_avatar(
            &top.channel_id,
            &top.channel_name,
            top.avatar_url.as_deref(),
            96.0,
            visual.accent,
            34.0,
        ))
        .child(
            view()
                .items_center()
                .gap_1()
                .child(
                    text(top.channel_name.clone())
                        .text_3xl()
                        .font_weight(FontWeight::BOLD)
                        .text_center()
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text(format!(
                        "Commanded {:.1}% of your entire {} listening & watch time",
                        top.share_percent, s.period_label
                    ))
                    .text_sm()
                    .text_center()
                    .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        .child(
            view()
                .w_full()
                .max_w(px(580.0))
                .grid()
                .grid_cols(3u16)
                .gap_3()
                .child(cinema_stat_card(
                    IconId::History,
                    visual.accent,
                    "Total Time",
                    format_recap_duration(top.total_secs),
                    format!("{hours:.1} hours"),
                ))
                .child(cinema_stat_card(
                    IconId::Play,
                    "#38bdf8",
                    "Play Count",
                    top.play_count.to_string(),
                    if top.play_count == 1 {
                        "session".to_owned()
                    } else {
                        "sessions".to_owned()
                    },
                ))
                .child(cinema_stat_card(
                    IconId::BarChart,
                    "#34d399",
                    "Share of Total",
                    format!("{:.1}%", top.share_percent),
                    "of all playback".to_owned(),
                )),
        )
        .child(match openable_channel {
            Some(cid) => cinema_action_pill(
                IconId::Channels,
                "Open Channel Page",
                visual.accent,
                move || store.open_channel(cid.clone(), Some(cname_for_click.clone())),
            )
            .into_element(),
            None => cinema_action_pill(
                IconId::MusicNote,
                "Browse Local Media",
                "#34d399",
                move || store.navigate(AppRoute::LocalMedia),
            )
            .into_element(),
        })
}

/// Slide 4: Top 5 Creators & Artists Leaderboard.
fn render_slide_4_top_creators_list(
    store: AppStore,
    s: &YearRecapSummary,
    visual: SlideVisual,
) -> View {
    if s.top_channels.is_empty() {
        return render_slide_fallback(
            IconId::Channels,
            visual.accent,
            "Top Creators Leaderboard Empty",
            "Watch channels or play local artists to populate your Top 5 leaderboard.",
        );
    }

    let max_share = s
        .top_channels
        .iter()
        .take(5)
        .map(|c| c.share_percent)
        .filter(|p| p.is_finite() && *p > 0.0)
        .fold(0.0_f32, f32::max);

    let mut rows = view().w_full().gap_2();
    for (idx, ch) in s.top_channels.iter().take(5).enumerate() {
        rows = rows.child(render_creator_rank_row(store, idx, ch, max_share, visual));
    }

    view()
        .w_full()
        .gap_4()
        .child(
            view()
                .gap_1()
                .child(
                    text("Top 5 Creators & Artists")
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text("Ranked by cumulative local watch and listening time. Click any online channel to visit it.")
                        .text_sm()
                        .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        .child(rows)
}

fn render_creator_rank_row(
    store: AppStore,
    idx: usize,
    ch: &RecapChannelRank,
    max_share: f32,
    visual: SlideVisual,
) -> AnyElement {
    let rank_hex = match idx {
        0 => "#fbbf24",
        1 => visual.accent,
        2 => "#38bdf8",
        3 => "#a78bfa",
        _ => "#f472b6",
    };
    let bar_ratio = if max_share > 0.0 && ch.share_percent.is_finite() {
        (ch.share_percent / max_share).clamp(0.06, 1.0)
    } else {
        0.08
    };
    let openable_channel = parse_online_channel_id(&ch.channel_id);
    let is_online_channel = openable_channel.is_some();

    let inner = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap_3()
        .child(
            view().w(px(30.0)).items_center().justify_center().child(
                text(format!("#{}", idx + 1))
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .tabular_nums()
                    .text_color(adaptive_color_from_hex(rank_hex, 1.0)),
            ),
        )
        .child(render_creator_avatar(
            &ch.channel_id,
            &ch.channel_name,
            ch.avatar_url.as_deref(),
            42.0,
            rank_hex,
            15.0,
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap_1()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            text(ch.channel_name.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        )
                        .child(is_online_channel.then(|| {
                            text("Open Channel")
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(adaptive_color_from_hex(visual.accent, 0.95))
                        })),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(adaptive_color_from_hex(GLASS_WHITE, 0.14))
                        .child(
                            view()
                                .h_full()
                                .w(relative(bar_ratio))
                                .rounded_full()
                                .bg(adaptive_color_from_hex(rank_hex, 0.95)),
                        ),
                ),
        )
        .child(
            view()
                .items_end()
                .gap(px(2.0))
                .child(
                    text(format_recap_duration(ch.total_secs))
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .tabular_nums()
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text(format!(
                        "{} plays | {:.1}%",
                        ch.play_count, ch.share_percent
                    ))
                    .text_xs()
                    .tabular_nums()
                    .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        );

    if let Some(cid) = openable_channel {
        let cname = ch.channel_name.clone();
        button()
            .accessibility_label(format!("Open channel {}", ch.channel_name))
            .on_press(move || store.open_channel(cid.clone(), Some(cname.clone())))
            .w_full()
            .px_4()
            .py_3()
            .rounded_xl()
            .bg(adaptive_color_from_hex(GLASS_WHITE, 0.07))
            .border_1()
            .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.13))
            .transition_colors()
            .duration(MOTION_INSTANT_MS)
            .hover(move |s| {
                s.bg(adaptive_color_from_hex(GLASS_WHITE, 0.13))
                    .border_color(adaptive_color_from_hex(visual.accent, 0.55))
            })
            .active(|s| {
                if reduce_motion() {
                    s.opacity(0.86)
                } else {
                    s.opacity(0.90).scale(PRESS_SCALE)
                }
            })
            .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
            .child(inner)
            .into_element()
    } else {
        view()
            .w_full()
            .px_4()
            .py_3()
            .rounded_xl()
            .bg(adaptive_color_from_hex(GLASS_WHITE, 0.07))
            .border_1()
            .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.12))
            .child(inner)
            .into_element()
    }
}

/// Slide 5: Top 5 Most-Played Videos & Local Tracks.
fn render_slide_5_top_media(store: AppStore, s: &YearRecapSummary, visual: SlideVisual) -> View {
    if s.top_videos.is_empty() {
        return render_slide_fallback(
            IconId::Play,
            visual.accent,
            "No Most-Played Titles Yet",
            "Replay your favorite videos, talks, or local tracks to see them ranked here.",
        );
    }

    let mut rows = view().w_full().gap_2();
    for (idx, item) in s.top_videos.iter().take(5).enumerate() {
        rows = rows.child(render_top_media_row(store, idx, item, visual));
    }

    view()
        .w_full()
        .gap_4()
        .child(
            view()
                .gap_1()
                .child(
                    text("Top 5 Most-Played Videos & Local Tracks")
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text("Your most replayed moments across online streams and local media files.")
                        .text_sm()
                        .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        .child(rows)
}

fn render_top_media_row(
    store: AppStore,
    idx: usize,
    v: &RecapVideoRank,
    visual: SlideVisual,
) -> View {
    let rank_hex = if idx == 0 { "#fbbf24" } else { visual.accent };
    let thumb_url = v
        .thumbnail_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_owned);
    let (badge_icon, badge_hex) = source_kind_icon_and_color(v.source_kind);
    let local_path_opt = v
        .local_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned);
    let online_video_id = VideoId::try_new(&v.media_id).ok();
    let can_play = local_path_opt.is_some() || online_video_id.is_some();
    let play_title = v.title.clone();

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_xl()
        .bg(adaptive_color_from_hex(GLASS_WHITE, 0.07))
        .border_1()
        .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.13))
        .child(
            view().w(px(28.0)).items_center().justify_center().child(
                text(format!("#{}", idx + 1))
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .tabular_nums()
                    .text_color(adaptive_color_from_hex(rank_hex, 1.0)),
            ),
        )
        // Thumbnail or crisp local audio/video icon badge
        .child(
            view()
                .w(px(74.0))
                .h(px(42.0))
                .rounded_md()
                .overflow_hidden()
                .relative()
                .flex_shrink_0()
                .bg(adaptive_color_from_hex(badge_hex, 0.22))
                .border_1()
                .border_color(adaptive_color_from_hex(badge_hex, 0.40))
                .items_center()
                .justify_center()
                .child(icon_svg_tinted(badge_icon, badge_hex, 20.0))
                .child(thumb_url.map(|url| {
                    image(ImageSrc::from(SharedString::from(url)))
                        .absolute()
                        .inset_0()
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Cover)
                })),
        )
        // Title, creator, and source category
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(
                    text(v.title.clone())
                        .w_full()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text(format!(
                        "{}  |  {}",
                        if v.creator_name.trim().is_empty() {
                            "Local Library"
                        } else {
                            v.creator_name.as_str()
                        },
                        source_kind_label(v.source_kind)
                    ))
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        // Duration & Play Count
        .child(
            view()
                .items_end()
                .gap(px(2.0))
                .child(
                    text(format_recap_duration(v.total_secs))
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .tabular_nums()
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text(format!(
                        "{} {}",
                        v.play_count,
                        if v.play_count == 1 { "play" } else { "plays" }
                    ))
                    .text_xs()
                    .tabular_nums()
                    .text_color(adaptive_color_from_hex(INK_SUBTLE, 1.0)),
                ),
        )
        // Play Action Button
        .child(can_play.then(move || {
            button()
                .accessibility_label(format!("Play {play_title}"))
                .on_press(move || {
                    if let Some(ref lp) = local_path_opt {
                        store.play_local_file_path(Path::new(lp));
                    } else if let Some(ref vid) = online_video_id {
                        store.open_watch_by_id(vid.clone(), None, 0);
                    }
                })
                .flex_row()
                .items_center()
                .justify_center()
                .gap_1()
                .h(px(30.0))
                .px_3()
                .rounded_full()
                .bg(adaptive_color_from_hex(visual.accent, 0.24))
                .border_1()
                .border_color(adaptive_color_from_hex(visual.accent, 0.55))
                .transition_colors()
                .duration(MOTION_INSTANT_MS)
                .hover(move |s| s.bg(adaptive_color_from_hex(visual.accent, 0.42)))
                .active(|s| {
                    if reduce_motion() {
                        s.opacity(0.84)
                    } else {
                        s.opacity(0.88).scale(PRESS_SCALE)
                    }
                })
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(icon_svg_tinted(IconId::Play, INK_PRIMARY, 13.0))
                .child(
                    text("Play")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
        }))
}

/// Slide 6: Online vs Local Media Breakdown & Top Topics.
fn render_slide_6_breakdown_topics(s: &YearRecapSummary, visual: SlideVisual) -> View {
    let split = s.format_split;
    let online_secs = split.total_online_secs();
    let local_secs = split.total_local_secs();
    let grand_total = online_secs.saturating_add(local_secs);
    let online_pct = percent_of(online_secs, grand_total);
    let local_pct = percent_of(local_secs, grand_total);
    let online_ratio = ratio_of(online_secs, grand_total);
    let local_ratio = ratio_of(local_secs, grand_total);

    let buckets: [(&str, u64, &str, IconId); 6] = [
        (
            "Online Videos",
            split.online_video_secs,
            "#38bdf8",
            IconId::Play,
        ),
        (
            "Online Shorts",
            split.online_short_secs,
            "#f472b6",
            IconId::Sparkle,
        ),
        (
            "Online Live",
            split.online_live_secs,
            "#ef4444",
            IconId::RadioLive,
        ),
        (
            "Local Videos",
            split.local_video_secs,
            "#a78bfa",
            IconId::HardDrive,
        ),
        (
            "Local Music",
            split.local_music_secs,
            "#34d399",
            IconId::MusicNote,
        ),
        (
            "Local Audio",
            split.local_audio_secs,
            "#fbbf24",
            IconId::AudioOnly,
        ),
    ];

    let mut breakdown_rows = view().w_full().gap_2();
    for (label, secs, hex, icon) in buckets {
        let pct = percent_of(secs, grand_total);
        let bar_frac = if secs > 0 {
            ratio_of(secs, grand_total).clamp(0.03, 1.0)
        } else {
            0.0
        };
        breakdown_rows = breakdown_rows.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    view()
                        .w(px(126.0))
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icon_svg_tinted(icon, hex, 14.0))
                        .child(
                            text(label)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .h(px(8.0))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(adaptive_color_from_hex(GLASS_WHITE, 0.12))
                        .child((bar_frac > 0.0).then(|| {
                            view()
                                .h_full()
                                .w(relative(bar_frac))
                                .rounded_full()
                                .bg(adaptive_color_from_hex(hex, 0.95))
                        })),
                )
                .child(
                    view()
                        .w(px(110.0))
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(
                            text(format_recap_duration(secs))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        )
                        .child(
                            text(format!("{pct:.0}%"))
                                .text_xs()
                                .tabular_nums()
                                .text_color(adaptive_color_from_hex(INK_SUBTLE, 1.0)),
                        ),
                ),
        );
    }

    let topics_block = if s.top_keywords.is_empty() {
        view()
            .child(
                text("Topic chips appear automatically from video and audio titles as your library grows.")
                    .text_xs()
                    .text_color(adaptive_color_from_hex(INK_SUBTLE, 1.0)),
            )
    } else {
        let mut chips = view().w_full().flex_row().flex_wrap().gap_2();
        for (idx, (keyword, count)) in s.top_keywords.iter().take(12).enumerate() {
            let chip_hex = TOPIC_CHIP_COLORS[idx % TOPIC_CHIP_COLORS.len()];
            chips = chips.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px_3()
                    .py(px(5.0))
                    .rounded_full()
                    .bg(adaptive_color_from_hex(chip_hex, 0.18))
                    .border_1()
                    .border_color(adaptive_color_from_hex(chip_hex, 0.45))
                    .child(
                        text(format!("#{keyword}"))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                    )
                    .child(
                        text(count.to_string())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .tabular_nums()
                            .text_color(adaptive_color_from_hex(chip_hex, 1.0)),
                    ),
            );
        }
        chips
    };

    view()
        .w_full()
        .gap_4()
        .child(
            view()
                .gap_1()
                .child(
                    text("Online vs Local Media & Top Topics")
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                )
                .child(
                    text(format!(
                        "Online {:.0}% ({})  |  Local {:.0}% ({})",
                        online_pct,
                        format_recap_duration(online_secs),
                        local_pct,
                        format_recap_duration(local_secs)
                    ))
                    .text_sm()
                    .tabular_nums()
                    .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        // Overall Online vs Local segmented bar + 6-category proportional bars
        .child(
            view()
                .w_full()
                .p_4()
                .rounded_2xl()
                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.06))
                .border_1()
                .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.12))
                .gap_3()
                .child(
                    view()
                        .w_full()
                        .h(px(10.0))
                        .rounded_full()
                        .overflow_hidden()
                        .flex_row()
                        .bg(adaptive_color_from_hex(GLASS_WHITE, 0.12))
                        .child((online_ratio > 0.0).then(|| {
                            view()
                                .h_full()
                                .w(relative(online_ratio))
                                .bg(adaptive_color_from_hex(visual.accent, 1.0))
                        }))
                        .child((local_ratio > 0.0).then(|| {
                            view()
                                .h_full()
                                .w(relative(local_ratio))
                                .bg(adaptive_color_from_hex("#34d399", 1.0))
                        })),
                )
                .child(breakdown_rows),
        )
        // Vibrant Topic Tag Chips
        .child(
            view()
                .w_full()
                .p_4()
                .rounded_2xl()
                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.06))
                .border_1()
                .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.12))
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icon_svg_tinted(IconId::Hash, visual.accent, 15.0))
                        .child(
                            text("Top Topics & Themes")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        ),
                )
                .child(topics_block),
        )
}

/// Slide 7: Complete Summary Poster Card with Replay Story and HTML / Markdown export actions.
fn render_slide_7_poster(store: AppStore, s: &YearRecapSummary, visual: SlideVisual) -> View {
    let top_creator_name = s
        .top_channels
        .first()
        .map(|c| c.channel_name.clone())
        .unwrap_or_else(|| "None yet".to_owned());
    let top_creator_sub = s
        .top_channels
        .first()
        .map(|c| {
            format!(
                "{} ({:.0}%)",
                format_recap_duration(c.total_secs),
                c.share_percent
            )
        })
        .unwrap_or_else(|| "No creator data".to_owned());

    let top_track_title = s
        .top_videos
        .first()
        .map(|v| v.title.clone())
        .unwrap_or_else(|| "None yet".to_owned());
    let top_track_sub = s
        .top_videos
        .first()
        .map(|v| {
            format!(
                "{} ({} plays)",
                format_recap_duration(v.total_secs),
                v.play_count
            )
        })
        .unwrap_or_else(|| "No track data".to_owned());

    let online_secs = s.format_split.total_online_secs();
    let local_secs = s.format_split.total_local_secs();
    let total_split = online_secs.saturating_add(local_secs);
    let online_pct = percent_of(online_secs, total_split);
    let local_pct = percent_of(local_secs, total_split);

    view()
        .w_full()
        .gap_4()
        // Poster Masthead
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .p_4()
                .rounded_2xl()
                .bg(adaptive_color_from_hex(GLASS_WHITE, 0.07))
                .border_1()
                .border_color(adaptive_color_from_hex(visual.accent, 0.36))
                .child(
                    view()
                        .gap(px(2.0))
                        .child(
                            text("ECCLESIA TUBE  |  100% PRIVATE LOCAL POSTER")
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(adaptive_color_from_hex(visual.accent, 1.0)),
                        )
                        .child(
                            text(format!("{} Summary Poster", s.period_label))
                                .text_2xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
                        ),
                )
                .child(
                    view()
                        .items_end()
                        .child(
                            text("TOTAL TIME")
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(adaptive_color_from_hex(INK_SUBTLE, 1.0)),
                        )
                        .child(
                            text(format_recap_duration(s.total_watch_secs))
                                .text_3xl()
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .tabular_nums()
                                .text_color(adaptive_color_from_hex(visual.accent, 1.0)),
                        ),
                ),
        )
        // Compact All-In-One 3x2 Highlights Grid
        .child(
            view()
                .w_full()
                .grid()
                .grid_cols(3u16)
                .gap_3()
                .child(poster_tile(
                    "#1 Creator / Artist",
                    top_creator_name,
                    top_creator_sub,
                    "#fbbf24",
                ))
                .child(poster_tile(
                    "#1 Track / Video",
                    top_track_title,
                    top_track_sub,
                    "#f472b6",
                ))
                .child(poster_tile(
                    "Peak Month",
                    s.peak_month_name.clone(),
                    format_recap_duration(s.peak_month_secs),
                    "#38bdf8",
                ))
                .child(poster_tile(
                    "Longest Streak",
                    format!("{} days", s.longest_streak_days),
                    format!("{} active days total", s.active_days_count),
                    "#34d399",
                ))
                .child(poster_tile(
                    "Listener Persona",
                    s.listening_persona.clone(),
                    format!("Peak {:02}:00 UTC", s.peak_hour_of_day),
                    "#a78bfa",
                ))
                .child(poster_tile(
                    "Online vs Local",
                    format!("{online_pct:.0}% / {local_pct:.0}%"),
                    format!(
                        "{} online | {} local",
                        format_recap_duration(online_secs),
                        format_recap_duration(local_secs)
                    ),
                    "#2dd4bf",
                )),
        )
        // Poster Footer Actions: Replay Story, Export HTML Poster, Export Markdown
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap_3()
                .pt(px(4.0))
                .child(cinema_action_pill(
                    IconId::Refresh,
                    "Replay Story",
                    visual.accent,
                    move || store.recap_jump_slide(0),
                ))
                .child(cinema_action_pill(
                    IconId::Upload,
                    "Export HTML Poster",
                    "#34d399",
                    move || store.export_recap_poster(true),
                ))
                .child(cinema_action_pill(
                    IconId::Copy,
                    "Export Markdown",
                    "#a78bfa",
                    move || store.export_recap_poster(false),
                )),
        )
}

/// Renders the Bottom Story Controls Row (`Previous`, `Slide X of 8`, `Pause / Auto-Play`, `Next`).
fn render_bottom_controls(store: AppStore, slide_idx: usize) -> View {
    let slide_title = SLIDE_VISUALS[slide_idx].title;
    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .px_4()
        .py_3()
        .rounded_2xl()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(ui_button(
            "Previous",
            ButtonVariant::Outline,
            ControlSize::Md,
            move || store.recap_prev_slide(),
        ))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    view()
                        .items_center()
                        .child(
                            text(format!("Slide {} of {}", slide_idx + 1, RECAP_SLIDE_COUNT))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text(slide_title)
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(ui_button(
                    move || {
                        if store.recap_auto_play.get() {
                            SharedString::from("Pause")
                        } else {
                            SharedString::from("Auto-Play")
                        }
                    },
                    ButtonVariant::Secondary,
                    ControlSize::Sm,
                    move || store.recap_toggle_autoplay(),
                )),
        )
        .child(ui_button(
            "Next",
            ButtonVariant::Primary,
            ControlSize::Md,
            move || store.recap_next_slide(),
        ))
}

/// Renders a circular portrait with a real remote avatar `ImageSrc` overlaid on top of a
/// deterministic vibrant monogram fallback circle.
fn render_creator_avatar(
    channel_id: &str,
    channel_name: &str,
    avatar_url: Option<&str>,
    size_px: f32,
    border_hex: &str,
    monogram_font_px: f32,
) -> View {
    let initials = creator_monogram(channel_name);
    let bg_hex = deterministic_monogram_hex(channel_id, channel_name);
    let cleaned_url = avatar_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_owned);

    view()
        .w(px(size_px))
        .h(px(size_px))
        .rounded_full()
        .overflow_hidden()
        .relative()
        .flex_shrink_0()
        .border_2()
        .border_color(adaptive_color_from_hex(border_hex, 0.85))
        .bg(adaptive_color_from_hex(bg_hex, 1.0))
        .items_center()
        .justify_center()
        .shadow_md()
        .child(
            text(initials)
                .text_size(px(monogram_font_px))
                .font_weight(FontWeight::BOLD)
                .text_color(adaptive_color_from_hex(GLASS_WHITE, 1.0)),
        )
        .child(cleaned_url.map(|url| {
            image(ImageSrc::from(SharedString::from(url)))
                .absolute()
                .inset_0()
                .w_full()
                .h_full()
                .object_fit(ResizeMode::Cover)
        }))
}

fn cinema_stat_card(
    icon: IconId,
    accent_hex: &'static str,
    label: &'static str,
    value: String,
    subtitle: String,
) -> View {
    view()
        .p_4()
        .rounded_2xl()
        .bg(adaptive_color_from_hex(GLASS_WHITE, 0.07))
        .border_1()
        .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.13))
        .gap_1()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(icon_svg_tinted(icon, accent_hex, 15.0))
                .child(
                    text(label)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        .child(
            text(value)
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .tabular_nums()
                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
        )
        .child(
            text(subtitle)
                .text_xs()
                .truncate()
                .text_color(adaptive_color_from_hex(INK_SUBTLE, 1.0)),
        )
}

fn cinema_big_metric_tile(
    icon: IconId,
    accent_hex: &'static str,
    label: &'static str,
    value: String,
    subtitle: String,
) -> View {
    view()
        .p_5()
        .rounded_2xl()
        .bg(adaptive_color_from_hex(GLASS_WHITE, 0.07))
        .border_1()
        .border_color(adaptive_color_from_hex(accent_hex, 0.30))
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    view()
                        .w(px(30.0))
                        .h(px(30.0))
                        .rounded_lg()
                        .bg(adaptive_color_from_hex(accent_hex, 0.18))
                        .items_center()
                        .justify_center()
                        .child(icon_svg_tinted(icon, accent_hex, 16.0)),
                )
                .child(
                    text(label)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
                ),
        )
        .child(
            text(value)
                .text_size(px(34.0))
                .font_weight(FontWeight::EXTRA_BOLD)
                .tabular_nums()
                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
        )
        .child(
            text(subtitle)
                .text_xs()
                .text_color(adaptive_color_from_hex(INK_SUBTLE, 1.0)),
        )
}

fn poster_tile(label: &'static str, value: String, subtitle: String, accent_hex: &str) -> View {
    view()
        .p_3()
        .rounded_xl()
        .bg(adaptive_color_from_hex(GLASS_WHITE, 0.07))
        .border_1()
        .border_color(adaptive_color_from_hex(GLASS_WHITE, 0.13))
        .gap(px(4.0))
        .child(
            text(label)
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .uppercase()
                .text_color(adaptive_color_from_hex(accent_hex, 1.0)),
        )
        .child(
            text(value)
                .w_full()
                .truncate()
                .text_base()
                .font_weight(FontWeight::BOLD)
                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
        )
        .child(
            text(subtitle)
                .w_full()
                .truncate()
                .text_xs()
                .tabular_nums()
                .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
        )
}

fn cinema_action_pill(
    icon: IconId,
    label: &'static str,
    accent_hex: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .h(px(36.0))
        .px_4()
        .rounded_full()
        .bg(adaptive_color_from_hex(accent_hex, 0.22))
        .border_1()
        .border_color(adaptive_color_from_hex(accent_hex, 0.58))
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| s.bg(adaptive_color_from_hex(accent_hex, 0.38)))
        .active(|s| {
            if reduce_motion() {
                s.opacity(0.84)
            } else {
                s.opacity(0.88).scale(PRESS_SCALE)
            }
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(icon_svg_tinted(icon, INK_PRIMARY, 15.0))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
        )
}

fn render_slide_fallback(
    icon: IconId,
    accent_hex: &'static str,
    title: &'static str,
    hint: &'static str,
) -> View {
    view()
        .w_full()
        .items_center()
        .justify_center()
        .gap_3()
        .py_8()
        .child(
            view()
                .w(px(56.0))
                .h(px(56.0))
                .rounded_full()
                .bg(adaptive_color_from_hex(accent_hex, 0.18))
                .items_center()
                .justify_center()
                .child(icon_svg_tinted(icon, accent_hex, 26.0)),
        )
        .child(
            text(title)
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .text_center()
                .text_color(adaptive_color_from_hex(INK_PRIMARY, 1.0)),
        )
        .child(
            text(hint)
                .max_w(px(460.0))
                .text_sm()
                .text_center()
                .text_color(adaptive_color_from_hex(INK_MUTED, 1.0)),
        )
}

fn axis_tick_label(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(10.0))
        .tabular_nums()
        .text_color(adaptive_color_from_hex(INK_SUBTLE, 1.0))
}

fn parse_online_channel_id(raw: &str) -> Option<ChannelId> {
    let trimmed = raw.trim();
    if !trimmed.starts_with("UC") {
        return None;
    }
    ChannelId::try_new(trimmed).ok()
}

fn creator_monogram(name: &str) -> String {
    let mut initials = String::new();
    for part in name.split_whitespace().take(2) {
        if let Some(ch) = part.chars().next() {
            for upper in ch.to_uppercase() {
                initials.push(upper);
            }
        }
    }
    if initials.is_empty() {
        "?".to_owned()
    } else {
        initials
    }
}

fn deterministic_monogram_hex(channel_id: &str, channel_name: &str) -> &'static str {
    let seed = if channel_id.trim().is_empty() {
        channel_name
    } else {
        channel_id
    };
    let hash = seed.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(usize::from(b))
    });
    MONOGRAM_PALETTE[hash % MONOGRAM_PALETTE.len()]
}

fn source_kind_label(kind: PlaybackSourceKind) -> &'static str {
    match kind {
        PlaybackSourceKind::OnlineVideo => "Online Video",
        PlaybackSourceKind::OnlineShort => "Online Short",
        PlaybackSourceKind::OnlineLive => "Online Live",
        PlaybackSourceKind::LocalVideo => "Local Video",
        PlaybackSourceKind::LocalMusic => "Local Music",
        PlaybackSourceKind::LocalAudio => "Local Audio",
    }
}

fn source_kind_icon_and_color(kind: PlaybackSourceKind) -> (IconId, &'static str) {
    match kind {
        PlaybackSourceKind::OnlineVideo => (IconId::Play, "#38bdf8"),
        PlaybackSourceKind::OnlineShort => (IconId::Sparkle, "#f472b6"),
        PlaybackSourceKind::OnlineLive => (IconId::RadioLive, "#ef4444"),
        PlaybackSourceKind::LocalVideo => (IconId::HardDrive, "#a78bfa"),
        PlaybackSourceKind::LocalMusic => (IconId::MusicNote, "#34d399"),
        PlaybackSourceKind::LocalAudio => (IconId::AudioOnly, "#fbbf24"),
    }
}

fn ratio_of(part: u64, total: u64) -> f32 {
    if total == 0 || part == 0 {
        0.0
    } else {
        (part as f64 / total as f64).clamp(0.0, 1.0) as f32
    }
}

fn percent_of(part: u64, total: u64) -> f32 {
    ratio_of(part, total) * 100.0
}
