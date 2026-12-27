//! Zone 2 unified top omnibar: Back/Forward/Refresh, Search & Direct URL paste-to-play,
//! structured Search Filters bar, Downloads badge, Focus Mode toggle, and `Ctrl+K` Command Palette.

use ecclesia_tube_core::{
    SearchDateFilter, SearchDurationFilter, SearchFeatureFilter, SearchSortOrder, SearchTypeFilter,
    UiLayoutStyle,
};
use nsh_base::{button, input, theme};
use nsh_core::prelude::*;

use crate::state::{AppRoute, AppStore, SettingsCategory};
use crate::ui::components::{
    BadgeTone, PillState, ui_badge, ui_keycap, ui_pill_toggle, ui_scaled_icon_button,
};
use crate::ui::icons::{IconId, ui_icon};

/// Renders Zone 2 omnibar and its collapsible Search Filters strip.
pub(crate) fn omnibar(store: AppStore) -> impl IntoElement {
    let toolbar_icon_px = move || (store.current_icon_size_px() * 0.948).clamp(16.0, 32.0);

    let search_hidden = move || {
        store.settings.with(|s| s.parental.hide_search_bar) && !store.parental_unlocked.get()
    };

    view()
        .w_full()
        .bg(move || theme().background)
        .border_b_1()
        .border_color(move || theme().border)
        // Main top toolbar row: Cinema Modern (airy 54 px + pill search) vs Classic Desktop (48 px)
        .child(dynamic(move || {
            let is_modern = store.ui_layout_style() == UiLayoutStyle::CinemaModern;
            if is_modern {
                render_cinema_modern_omnibar_row(store, toolbar_icon_px, search_hidden)
                    .into_element()
            } else {
                render_classic_omnibar_row(store, toolbar_icon_px, search_hidden).into_element()
            }
        }))
        // Live opt-in Search Autocomplete Suggestions dropdown strip
        .child(when(
            move || {
                !search_hidden()
                    && store.search_suggestions_open.get()
                    && store.search_suggestions.with(|s| !s.is_empty())
            },
            move || {
                view()
                    .w_full()
                    .px_3()
                    .py_2()
                    .bg(move || theme().popover)
                    .border_t_1()
                    .border_color(move || theme().border)
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        text(move || store.tr("search.autocomplete_heading"))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().muted_foreground),
                    )
                    .child(dynamic(move || {
                        let mut row = view().flex_row().flex_wrap().items_center().gap_1();
                        for suggestion in store.search_suggestions.get().into_iter().take(8) {
                            let s_click = suggestion.clone();
                            row = row.child(
                                button()
                                    .on_press(move || {
                                        store.omnibar_text.set(s_click.clone());
                                        store.search_suggestions_open.set(false);
                                        store.execute_search(&s_click);
                                    })
                                    .px_2()
                                    .py_1()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(move || theme().border)
                                    .bg(move || theme().secondary)
                                    .hover(|s| s.bg(move || theme().accent))
                                    .child(
                                        text(suggestion)
                                            .text_xs()
                                            .text_color(move || theme().secondary_foreground),
                                    ),
                            );
                        }
                        row
                    }))
                    .child(
                        button()
                            .accessibility_label("Dismiss suggestions")
                            .on_press(move || store.search_suggestions_open.set(false))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .hover(|s| s.bg(move || theme().accent))
                            .child(
                                text("Dismiss")
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            ),
                    )
            },
        ))
        // Collapsible Search Filters strip
        .child(when(
            move || store.search_filters_open.get() && !search_hidden(),
            move || render_search_filters_bar(store),
        ))
}

fn render_cinema_modern_omnibar_row(
    store: AppStore,
    toolbar_icon_px: impl Fn() -> f32 + Copy + 'static,
    search_hidden: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    view()
        .w_full()
        .min_h(px(40.0))
        .px_3()
        .py(px(3.0))
        .flex_row()
        .items_center()
        .gap_3()
        // Far-left Sidebar 3-click toggle + compact Back / Forward / Refresh
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(ui_scaled_icon_button(
                    IconId::Sidebar,
                    move || store.tr("palette.cmd.toggle_sidebar"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.cycle_sidebar_mode(),
                ))
                .child(ui_scaled_icon_button(
                    IconId::ArrowBack,
                    move || store.tr("common.back"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.go_back(),
                ))
                .child(ui_scaled_icon_button(
                    IconId::ArrowForward,
                    move || store.tr("common.forward"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.go_forward(),
                ))
                .child(ui_scaled_icon_button(
                    IconId::Refresh,
                    move || store.tr("common.refresh"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.refresh_feeds(),
                )),
        )
        // Centered rounded-full pill search bar with integrated right-cap search trigger
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_center()
                .child(when(
                    move || !search_hidden(),
                    move || {
                        view()
                            .flex_1()
                            .max_w(px(620.0))
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                view()
                                    .flex_1()
                                    .h(px(32.0))
                                    .flex_row()
                                    .items_center()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(move || theme().input)
                                    .bg(move || theme().background)
                                    .overflow_hidden()
                                    .child(
                                        input()
                                            .element_ref(&store.omnibar_input_ref)
                                            .value(move || store.omnibar_text.get())
                                            .on_change(move |next: &str| {
                                                store.on_omnibar_input_change(next);
                                            })
                                            .on_submit(move |val: &str| {
                                                store.search_suggestions_open.set(false);
                                                store.submit_omnibar(val);
                                            })
                                            .placeholder(move || {
                                                store.tr("nav.omnibar.placeholder").to_string()
                                            })
                                            .placeholder_color(|| color(theme().muted_foreground))
                                            .caret_color(|| color(theme().primary))
                                            .h_full()
                                            .px_4()
                                            .text_sm()
                                            .text_color(move || theme().foreground)
                                            .bg(AdaptiveColor::TRANSPARENT)
                                            .flex_1(),
                                    )
                                    .child(
                                        button()
                                            .accessibility_label(move || {
                                                Some(store.tr("search.title"))
                                            })
                                            .on_press(move || {
                                                store.search_suggestions_open.set(false);
                                                let q = store.omnibar_text.get_untracked();
                                                store.submit_omnibar(&q);
                                            })
                                            .h_full()
                                            .px_4()
                                            .border_l_1()
                                            .border_color(move || theme().border)
                                            .bg(move || theme().secondary)
                                            .hover(|s| s.bg(move || theme().accent))
                                            .items_center()
                                            .justify_center()
                                            .child(ui_icon(
                                                IconId::Search,
                                                palette_fn,
                                                icon_mode_fn,
                                                "foreground",
                                                toolbar_icon_px,
                                            )),
                                    ),
                            )
                            .child(when(
                                move || !store.omnibar_text.with(|q| q.trim().is_empty()),
                                move || {
                                    ui_scaled_icon_button(
                                        IconId::Star,
                                        move || store.tr("search.save_search"),
                                        toolbar_icon_px,
                                        || false,
                                        palette_fn,
                                        icon_mode_fn,
                                        move || store.save_current_search(),
                                    )
                                },
                            ))
                            .child(ui_scaled_icon_button(
                                IconId::Filter,
                                move || store.tr("search.filters"),
                                toolbar_icon_px,
                                move || store.search_filters_open.get(),
                                palette_fn,
                                icon_mode_fn,
                                move || {
                                    store.search_filters_open.update(|open| *open = !*open);
                                },
                            ))
                    },
                ))
                .child(when(search_hidden, || {
                    ui_badge("Search hidden by Parental Lock", BadgeTone::Warning)
                })),
        )
        // Minimal right utilities + far-right Context Drawer toggle
        .child(render_omnibar_trailing_utilities(
            store,
            toolbar_icon_px,
            true,
        ))
}

fn render_classic_omnibar_row(
    store: AppStore,
    toolbar_icon_px: impl Fn() -> f32 + Copy + 'static,
    search_hidden: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    view()
        .w_full()
        .min_h(px(40.0))
        .px_3()
        .py(px(3.0))
        .flex_row()
        .items_center()
        .gap_2()
        // Left Sidebar toggle + Back / Forward / Refresh cluster
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(ui_scaled_icon_button(
                    IconId::Sidebar,
                    move || store.tr("palette.cmd.toggle_sidebar"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.cycle_sidebar_mode(),
                ))
                .child(ui_scaled_icon_button(
                    IconId::ArrowBack,
                    move || store.tr("common.back"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.go_back(),
                ))
                .child(ui_scaled_icon_button(
                    IconId::ArrowForward,
                    move || store.tr("common.forward"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.go_forward(),
                ))
                .child(ui_scaled_icon_button(
                    IconId::Refresh,
                    move || store.tr("common.refresh"),
                    toolbar_icon_px,
                    || false,
                    palette_fn,
                    icon_mode_fn,
                    move || store.refresh_feeds(),
                )),
        )
        // Unified Search & Direct URL input
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .child(when(
                    move || !search_hidden(),
                    move || {
                        view()
                            .flex_1()
                            .max_w(px(680.0))
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(
                                input()
                                    .element_ref(&store.omnibar_input_ref)
                                    .value(move || store.omnibar_text.get())
                                    .on_change(move |next: &str| {
                                        store.on_omnibar_input_change(next);
                                    })
                                    .on_submit(move |val: &str| {
                                        store.search_suggestions_open.set(false);
                                        store.submit_omnibar(val);
                                    })
                                    .placeholder(move || {
                                        store.tr("nav.omnibar.placeholder").to_string()
                                    })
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
                                    .flex_1(),
                            )
                            .child(ui_scaled_icon_button(
                                IconId::Search,
                                move || store.tr("search.title"),
                                toolbar_icon_px,
                                || false,
                                palette_fn,
                                icon_mode_fn,
                                move || {
                                    store.search_suggestions_open.set(false);
                                    let q = store.omnibar_text.get_untracked();
                                    store.submit_omnibar(&q);
                                },
                            ))
                            .child(when(
                                move || !store.omnibar_text.with(|q| q.trim().is_empty()),
                                move || {
                                    ui_scaled_icon_button(
                                        IconId::Star,
                                        move || store.tr("search.save_search"),
                                        toolbar_icon_px,
                                        || false,
                                        palette_fn,
                                        icon_mode_fn,
                                        move || store.save_current_search(),
                                    )
                                },
                            ))
                            .child(ui_scaled_icon_button(
                                IconId::Filter,
                                move || store.tr("search.filters"),
                                toolbar_icon_px,
                                move || store.search_filters_open.get(),
                                palette_fn,
                                icon_mode_fn,
                                move || {
                                    store.search_filters_open.update(|open| *open = !*open);
                                },
                            ))
                    },
                ))
                .child(when(search_hidden, || {
                    ui_badge("Search hidden by Parental Lock", BadgeTone::Warning)
                })),
        )
        .child(render_omnibar_trailing_utilities(
            store,
            toolbar_icon_px,
            false,
        ))
}

fn render_omnibar_trailing_utilities(
    store: AppStore,
    toolbar_icon_px: impl Fn() -> f32 + Copy + 'static,
    pill_command: bool,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(
            button()
                .accessibility_label(move || Some(store.tr("nav.downloads")))
                .on_press(move || store.navigate(AppRoute::Downloads))
                .flex_row()
                .items_center()
                .gap_1()
                .h(px(38.0))
                .px_2()
                .rounded(move || theme().radius)
                .hover(|s| s.bg(move || theme().accent))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(ui_icon(
                    IconId::Downloads,
                    palette_fn,
                    icon_mode_fn,
                    "foreground",
                    toolbar_icon_px,
                ))
                .child(when(
                    move || store.downloads.with(|d| !d.is_empty()),
                    move || {
                        ui_badge(
                            move || SharedString::from(store.downloads.with(Vec::len).to_string()),
                            BadgeTone::Primary,
                        )
                    },
                )),
        )
        .child(ui_scaled_icon_button(
            IconId::FocusMode,
            move || store.tr("palette.cmd.toggle_focus_mode"),
            toolbar_icon_px,
            move || store.focus_mode.get(),
            palette_fn,
            icon_mode_fn,
            move || store.toggle_focus_mode(),
        ))
        .child(
            button()
                .accessibility_label(move || Some(store.tr("palette.cmd.open_palette")))
                .on_press(move || store.command_palette_open.set(true))
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(38.0))
                .when(pill_command, |b| b.px_3().rounded_full())
                .when(!pill_command, |b| {
                    b.px_2()
                        .rounded(move || theme().radius)
                        .border_1()
                        .border_color(move || theme().border)
                })
                .bg(move || theme().secondary)
                .hover(|s| s.bg(move || theme().accent))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(ui_icon(
                    IconId::Command,
                    palette_fn,
                    icon_mode_fn,
                    "foreground",
                    toolbar_icon_px,
                ))
                .child(ui_keycap("Ctrl+K")),
        )
        .child(ui_scaled_icon_button(
            IconId::HelpCircle,
            move || store.tr("settings.shortcuts_modal_title"),
            toolbar_icon_px,
            move || store.shortcuts_modal_open.get(),
            palette_fn,
            icon_mode_fn,
            move || store.shortcuts_modal_open.update(|v| *v = !*v),
        ))
        .child(ui_scaled_icon_button(
            IconId::Settings,
            move || store.tr("nav.settings"),
            toolbar_icon_px,
            move || store.settings_window_open.get(),
            palette_fn,
            icon_mode_fn,
            move || store.open_settings(SettingsCategory::Appearance),
        ))
        .child(when(
            move || matches!(store.current_route(), AppRoute::Watch(_)),
            move || {
                ui_scaled_icon_button(
                    IconId::PanelRight,
                    move || store.tr("drawer.toggle"),
                    toolbar_icon_px,
                    move || store.context_drawer_open.get(),
                    palette_fn,
                    icon_mode_fn,
                    move || store.toggle_context_drawer(),
                )
            },
        ))
}

fn render_search_filters_bar(store: AppStore) -> impl IntoElement {
    view()
        .w_full()
        .px_3()
        .py_2()
        .gap_2()
        .bg(move || theme().card)
        .border_t_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    text(move || store.tr("search.type.label"))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .child(type_pill(store, "All", SearchTypeFilter::All))
                .child(type_pill(store, "Videos", SearchTypeFilter::Video))
                .child(type_pill(store, "Shorts", SearchTypeFilter::Shorts))
                .child(type_pill(store, "Channels", SearchTypeFilter::Channel))
                .child(type_pill(store, "Playlists", SearchTypeFilter::Playlist))
                .child(
                    text(move || store.tr("search.duration.label"))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground)
                        .ml_2(),
                )
                .child(duration_pill(store, "Any", SearchDurationFilter::Any))
                .child(duration_pill(store, "< 4 min", SearchDurationFilter::Short))
                .child(duration_pill(
                    store,
                    "4-20 min",
                    SearchDurationFilter::Medium,
                ))
                .child(duration_pill(store, "> 20 min", SearchDurationFilter::Long))
                .child(
                    text(move || store.tr("search.time.label"))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground)
                        .ml_2(),
                )
                .child(date_pill(store, "Any", SearchDateFilter::Any))
                .child(date_pill(store, "Today", SearchDateFilter::Today))
                .child(date_pill(store, "Week", SearchDateFilter::ThisWeek))
                .child(date_pill(store, "Month", SearchDateFilter::ThisMonth))
                .child(
                    text("Features")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground)
                        .ml_2(),
                )
                .child(feature_pill(store, "Live", SearchFeatureFilter::Live))
                .child(feature_pill(store, "4K", SearchFeatureFilter::FourK))
                .child(feature_pill(store, "HD", SearchFeatureFilter::Hd))
                .child(feature_pill(store, "HDR", SearchFeatureFilter::Hdr))
                .child(feature_pill(store, "CC", SearchFeatureFilter::Subtitles))
                .child(feature_pill(
                    store,
                    "Creative Commons",
                    SearchFeatureFilter::CreativeCommons,
                ))
                .child(
                    text(move || store.tr("search.sort.label"))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground)
                        .ml_2(),
                )
                .child(sort_pill(store, "Relevance", SearchSortOrder::Relevance))
                .child(sort_pill(store, "Newest", SearchSortOrder::UploadDate))
                .child(sort_pill(store, "Views", SearchSortOrder::ViewCount)),
        )
}

fn type_pill(store: AppStore, label: &'static str, kind: SearchTypeFilter) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.search_filters.with(|f| f.kind == kind) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.search_filters.update(|f| f.kind = kind);
        },
    )
}

fn duration_pill(
    store: AppStore,
    label: &'static str,
    duration: SearchDurationFilter,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.search_filters.with(|f| f.duration == duration) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.search_filters.update(|f| f.duration = duration);
        },
    )
}

fn date_pill(store: AppStore, label: &'static str, date: SearchDateFilter) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.search_filters.with(|f| f.date == date) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.search_filters.update(|f| f.date = date);
        },
    )
}

fn sort_pill(store: AppStore, label: &'static str, sort: SearchSortOrder) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.search_filters.with(|f| f.sort == sort) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.search_filters.update(|f| f.sort = sort);
        },
    )
}

fn feature_pill(
    store: AppStore,
    label: &'static str,
    feature: SearchFeatureFilter,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.search_filters.with(|f| f.features.contains(&feature)) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.search_filters.update(|f| {
                if let Some(pos) = f.features.iter().position(|x| *x == feature) {
                    f.features.remove(pos);
                } else {
                    f.features.push(feature);
                }
            });
        },
    )
}
