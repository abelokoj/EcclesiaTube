//! Browse views: Subscriptions feed (`Videos`/`Shorts`/`Live`/`Posts`), Subscribed Channels
//! & Nested Folder tree manager, Live Explore (`Trending`/`Popular` + categories + region),
//! Live Global Search with pagination & Saved Searches, and Live Hashtag feed view.
//!
//! Adapts seamlessly between `UiLayoutStyle::CinemaModern` (default airy borderless `16:9`
//! cards and solid/soft pill chips) and `UiLayoutStyle::ClassicDesktop` (structured bordered
//! desktop cards and classic segmented pills).

use std::collections::{HashMap, HashSet};

use ecclesia_tube_core::{
    ChannelId, DistractionSettings, FeedItem, FeedKind, FilterSurface, FolderId, SearchResultItem,
    ShortsBehavior, Subscription, UiLayoutStyle, VideoSummary,
};
use ecclesia_tube_extract::ExploreCategory;
use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::state::{
    AppRoute, AppStore, BrowseLayout, ExploreTab, FeedSort, FolderTreeRow, SettingsCategory,
};
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, UiVideoCardCallbacks, UiVideoCardExtras,
    format_compact_count, format_display_title, format_duration, ui_badge,
    ui_borderless_icon_tooltip_button, ui_button, ui_empty_state, ui_icon_button, ui_input,
    ui_section_header, ui_separator, ui_soft_pill_button, ui_solid_pill_button, ui_surface,
    ui_video_card_rich,
};
use crate::ui::icons::{IconId, icon_svg, ui_icon};

/// Renders the Subscriptions feed view for the active profile or selected nested folder.
pub(crate) fn subscriptions_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let distraction_memo = computed(move || store.settings.with(|s| s.distraction.clone()));
    let subs_prefs_memo = computed(move || store.settings.with(|s| s.subscriptions.clone()));
    let layout_style_memo = computed(move || store.ui_layout_style());

    let filtered_feed = computed(move || {
        let active_kind = store.browse_feed_tab.get();
        let sort = store.browse_sort.get();
        let selected_folder = store.selected_folder_id.get();
        let _distraction = distraction_memo.get();
        let subs_prefs = subs_prefs_memo.get();
        let subs = store.subscriptions.get();
        let folders = store.folders.get();
        let memberships = store.channel_folder_memberships.get();

        let folder_scope: HashSet<FolderId> = if let Some(ref root_fid) = selected_folder {
            collect_descendant_folders(root_fid, &folders)
        } else {
            HashSet::new()
        };

        let folder_channels: HashSet<&str> = if selected_folder.is_some() {
            subs.iter()
                .filter(|s| {
                    let direct_match = s
                        .folder_id
                        .as_ref()
                        .is_some_and(|fid| folder_scope.contains(fid));
                    let multi_match = memberships
                        .get(s.channel_id.as_str())
                        .is_some_and(|fids| fids.iter().any(|fid| folder_scope.contains(fid)));
                    direct_match || multi_match
                })
                .map(|s| s.channel_id.as_str())
                .collect()
        } else {
            HashSet::new()
        };

        let mut filtered: Vec<FeedItem> = store
            .feed_items
            .get()
            .into_iter()
            .filter(|item| item.feed_kind == active_kind)
            .filter(|item| {
                selected_folder.is_none()
                    || folder_channels.contains(item.video.channel_id.as_str())
            })
            .filter(|item| store.should_show_video(&item.video, FilterSurface::SubscriptionsFeed))
            .collect();

        if subs_prefs.only_show_latest_from_channel {
            filtered.sort_by_key(|a| std::cmp::Reverse(a.video.published_unix));
            let limit = subs_prefs.latest_per_channel_limit.max(1) as usize;
            let mut per_channel_counts: HashMap<String, usize> = HashMap::new();
            filtered.retain(|item| {
                let cnt = per_channel_counts
                    .entry(item.video.channel_id.as_str().to_owned())
                    .or_insert(0);
                if *cnt < limit {
                    *cnt += 1;
                    true
                } else {
                    false
                }
            });
        }

        match sort {
            FeedSort::Newest => filtered.sort_by_key(|a| std::cmp::Reverse(a.video.published_unix)),
            FeedSort::Oldest => filtered.sort_by_key(|a| a.video.published_unix),
            FeedSort::Longest => filtered.sort_by_key(|a| std::cmp::Reverse(a.video.duration_secs)),
            FeedSort::Shortest => filtered.sort_by_key(|a| a.video.duration_secs),
            FeedSort::Title => filtered.sort_by(|a, b| a.video.title.cmp(&b.video.title)),
        }
        filtered
    });

    scroll().flex_1().child(
        view()
            .p_5()
            .gap_4()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(ui_section_header(
                        move || store.tr("nav.subscriptions"),
                        Some(SharedString::from(
                            "Local-first chronological feeds via conditional ETag RSS across Videos, Shorts, Live, and Posts.",
                        )),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(ui_icon_button(
                                IconId::Grid,
                                "Grid layout",
                                ControlSize::Sm,
                                move || matches!(store.browse_layout.get(), BrowseLayout::Grid),
                                palette_fn,
                                icon_mode_fn,
                                move || store.browse_layout.set(BrowseLayout::Grid),
                            ))
                            .child(ui_icon_button(
                                IconId::ListView,
                                "List layout",
                                ControlSize::Sm,
                                move || matches!(store.browse_layout.get(), BrowseLayout::List),
                                palette_fn,
                                icon_mode_fn,
                                move || store.browse_layout.set(BrowseLayout::List),
                            ))
                            .child(dynamic(move || {
                                let zoom = store.grid_zoom_percent();
                                (zoom != 100).then(move || {
                                    ui_button(
                                        SharedString::from(format!("{zoom}% (Reset)")),
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || store.reset_grid_zoom(),
                                    )
                                })
                            }))
                            .child(dynamic(move || {
                                if layout_style_memo.get() == UiLayoutStyle::CinemaModern {
                                    ui_soft_pill_button("Load Older", move || {
                                        store.load_deeper_subscription_uploads();
                                    })
                                    .into_element()
                                } else {
                                    ui_button(
                                        "Load Older",
                                        ButtonVariant::Outline,
                                        ControlSize::Sm,
                                        move || store.load_deeper_subscription_uploads(),
                                    )
                                    .into_element()
                                }
                            }))
                            .child(dynamic(move || {
                                if layout_style_memo.get() == UiLayoutStyle::CinemaModern {
                                    ui_soft_pill_button(
                                        move || store.tr("common.refresh"),
                                        move || store.refresh_feeds(),
                                    )
                                    .into_element()
                                } else {
                                    ui_button(
                                        move || store.tr("common.refresh"),
                                        ButtonVariant::Secondary,
                                        ControlSize::Sm,
                                        move || store.refresh_feeds(),
                                    )
                                    .into_element()
                                }
                            })),
                    ),
            )
            // Active nested folder scope banner
            .child(dynamic(move || {
                let fid = store.selected_folder_id.get()?;
                let folder_name = store.folders.with(|list| {
                    list.iter()
                        .find(|f| f.id == fid)
                        .map(|f| f.name.clone())
                        .unwrap_or_else(|| fid.as_str().to_owned())
                });
                Some(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .bg(move || theme().accent)
                        .border_1()
                        .border_color(move || theme().border)
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(icon_svg(IconId::Folder, palette_fn, "primary", 15.0))
                                .child(
                                    text(format!("Filtered by folder: {folder_name}"))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().accent_foreground),
                                ),
                        )
                        .child(ui_button(
                            "Show All Channels",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.selected_folder_id.set(None),
                        )),
                )
            }))
            // Feed kind tabs + sort pills + hide-watched + latest-per-channel toggle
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
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(when(
                                move || {
                                    !store
                                        .settings
                                        .with(|s| s.distraction.hide_subscriptions_videos_tab)
                                },
                                move || feed_kind_pill(store, "Videos", FeedKind::Videos),
                            ))
                            .child(when(
                                move || {
                                    store.settings.with(|s| {
                                        !s.distraction.hide_shorts
                                            && !s.distraction.hide_subscriptions_shorts_tab
                                            && !matches!(
                                                s.player.enhancements.shorts_behavior,
                                                ShortsBehavior::HideCompletely
                                            )
                                    })
                                },
                                move || feed_kind_pill(store, "Shorts", FeedKind::Shorts),
                            ))
                            .child(when(
                                move || {
                                    store.settings.with(|s| {
                                        !s.distraction.hide_live_streams
                                            && !s.distraction.hide_subscriptions_live_tab
                                    })
                                },
                                move || feed_kind_pill(store, "Live", FeedKind::Live),
                            ))
                            .child(when(
                                move || {
                                    !store
                                        .settings
                                        .with(|s| s.distraction.hide_subscriptions_posts_tab)
                                },
                                move || feed_kind_pill(store, "Posts", FeedKind::Posts),
                            )),
                    )
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(feed_sort_pill(store, "Newest", FeedSort::Newest))
                            .child(feed_sort_pill(store, "Oldest", FeedSort::Oldest))
                            .child(feed_sort_pill(store, "Longest", FeedSort::Longest))
                            .child(feed_sort_pill(store, "Shortest", FeedSort::Shortest))
                            .child(feed_sort_pill(store, "Title", FeedSort::Title))
                            .child(styled_filter_chip(
                                store,
                                "Latest / Channel",
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.subscriptions.only_show_latest_from_channel)
                                },
                                move || {
                                    store.update_settings(|s| {
                                        s.subscriptions.only_show_latest_from_channel =
                                            !s.subscriptions.only_show_latest_from_channel;
                                    });
                                },
                            ))
                            .child(styled_filter_chip(
                                store,
                                "Hide Watched",
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.distraction.hide_watched_in_feeds)
                                },
                                move || {
                                    store.update_settings(|s| {
                                        s.distraction.hide_watched_in_feeds =
                                            !s.distraction.hide_watched_in_feeds;
                                    });
                                },
                            )),
                    ),
            )
            // RSS Failed-Channels Recovery Banner
            .child(dynamic(move || {
                let failed = store.feed_failed_channels.get();
                if failed.is_empty() {
                    return None;
                }
                let preview: String = failed.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
                let suffix = if failed.len() > 4 {
                    format!(" (+{} more)", failed.len() - 4)
                } else {
                    String::new()
                };
                Some(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || theme().destructive)
                        .bg(move || theme().card)
                        .child(
                            view()
                                .flex_1()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(icon_svg(
                                    IconId::AlertTriangle,
                                    palette_fn,
                                    "destructive",
                                    16.0,
                                ))
                                .child(
                                    view()
                                        .flex_1()
                                        .gap_1()
                                        .child(
                                            text(format!(
                                                "{} channel feed(s) failed to refresh",
                                                failed.len()
                                            ))
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().destructive),
                                        )
                                        .child(
                                            text(format!("{preview}{suffix}"))
                                                .text_xs()
                                                .number_of_lines(2u32)
                                                .text_color(move || theme().muted_foreground),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(ui_button(
                                    "Retry Feeds",
                                    ButtonVariant::Primary,
                                    ControlSize::Xs,
                                    move || store.refresh_feeds(),
                                ))
                                .child(ui_button(
                                    "Dismiss",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || store.feed_failed_channels.set(Vec::new()),
                                )),
                        ),
                )
            }))
            // Optional status banner from conditional ETag refresh
            .child(dynamic(move || {
                store.feed_status_message.get().map(|msg| {
                    view()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .bg(move || theme().secondary)
                        .child(
                            text(msg)
                                .text_xs()
                                .text_color(move || theme().secondary_foreground),
                        )
                })
            }))
            // Feed items (Grid or List, with optional "New since last visit" divider)
            .child(dynamic(move || {
                render_filtered_feed(
                    store,
                    filtered_feed,
                    distraction_memo,
                    layout_style_memo,
                )
            })),
    )
}

fn collect_descendant_folders(
    root: &FolderId,
    all_folders: &[ecclesia_tube_core::SubscriptionFolder],
) -> HashSet<FolderId> {
    let mut visited = HashSet::new();
    visited.insert(root.clone());
    let mut changed = true;
    while changed {
        changed = false;
        for f in all_folders {
            if let Some(ref pid) = f.parent_id
                && visited.contains(pid)
                && visited.insert(f.id.clone())
            {
                changed = true;
            }
        }
    }
    visited
}

fn render_filtered_feed(
    store: AppStore,
    filtered_feed: Memo<Vec<FeedItem>>,
    distraction_memo: Memo<DistractionSettings>,
    layout_style_memo: Memo<UiLayoutStyle>,
) -> AnyElement {
    let palette_fn = move || store.current_palette();
    let layout = store.browse_layout.get();
    let layout_style = layout_style_memo.get();
    let distraction = distraction_memo.get();
    let show_divider = store
        .settings
        .with(|s| s.subscriptions.show_new_since_last_visit_divider)
        && matches!(store.browse_sort.get(), FeedSort::Newest);

    if store.subscriptions.with(Vec::is_empty) && store.feed_items.with(Vec::is_empty) {
        return view()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .child(ui_empty_state(
                IconId::Subscriptions,
                move || store.tr("subscriptions.empty_title"),
                move || store.tr("subscriptions.empty_hint"),
                palette_fn,
            ))
            .child(ui_button(
                move || store.tr("subscriptions.browse_explore"),
                ButtonVariant::Primary,
                ControlSize::Md,
                move || store.navigate(AppRoute::Explore),
            ))
            .into_element();
    }

    let filtered = filtered_feed.get();
    if filtered.is_empty() {
        return ui_empty_state(
            IconId::Subscriptions,
            "No items in this feed tab",
            "Switch category tabs, press Refresh, or adjust content filters.",
            palette_fn,
        )
        .into_element();
    }

    let last_visit_cutoff: Option<i64> = if show_divider {
        store
            .history
            .with(|hist| hist.iter().map(|h| h.watched_at_unix).max())
            .or_else(|| {
                filtered
                    .first()
                    .and_then(|item| item.video.published_unix)
                    .map(|newest| newest.saturating_sub(86_400))
            })
    } else {
        None
    };

    if let Some(cutoff) = last_visit_cutoff {
        let (newer, earlier): (Vec<FeedItem>, Vec<FeedItem>) = filtered
            .into_iter()
            .partition(|item| item.video.published_unix.is_some_and(|ts| ts > cutoff));
        if !newer.is_empty() && !earlier.is_empty() {
            return view()
                .gap_4()
                .child(render_feed_items_group(
                    store,
                    newer,
                    layout,
                    layout_style,
                    &distraction,
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .py_1()
                        .child(view().flex_1().child(ui_separator()))
                        .child(ui_badge("New since last visit", BadgeTone::Primary))
                        .child(view().flex_1().child(ui_separator())),
                )
                .child(render_feed_items_group(
                    store,
                    earlier,
                    layout,
                    layout_style,
                    &distraction,
                ))
                .into_element();
        }
        let combined = if newer.is_empty() { earlier } else { newer };
        return render_feed_items_group(store, combined, layout, layout_style, &distraction);
    }

    render_feed_items_group(store, filtered, layout, layout_style, &distraction)
}

fn render_feed_items_group(
    store: AppStore,
    items: Vec<FeedItem>,
    layout: BrowseLayout,
    layout_style: UiLayoutStyle,
    distraction: &DistractionSettings,
) -> AnyElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let is_modern = layout_style == UiLayoutStyle::CinemaModern;
    let hide_uploader = store
        .settings
        .with_untracked(|s| s.parental.hide_uploader_names)
        && !store.parental_unlocked.get_untracked();

    match layout {
        BrowseLayout::Grid => {
            let mut grid = view().flex_row().flex_wrap().gap_5();
            for item in items {
                grid = grid.child(render_video_card(
                    store,
                    item.video,
                    layout_style,
                    distraction,
                ));
            }
            grid.into_element()
        }
        BrowseLayout::List => {
            let mut list_col = view().gap_2();
            for item in items {
                let v = item.video;
                let v_watch = v.clone();
                let v_queue = v.clone();
                let v_next = v.clone();
                let v_pl = v.clone();
                let vid_dismiss = v.id.clone();
                let cid = v.channel_id.clone();
                let cname = v.channel_name.clone();
                let dearrow = store.dearrow_for_video(&v.id);
                let raw_title = dearrow
                    .as_ref()
                    .and_then(|d| d.title.as_deref())
                    .filter(|_| {
                        store
                            .settings
                            .with_untracked(|s| s.enrichment.dearrow_titles_enabled)
                    })
                    .unwrap_or(v.title.as_str());
                let title = format_display_title(raw_title, distraction.calm_titles);
                let dur = if v.is_live {
                    "LIVE".to_owned()
                } else if v.is_upcoming {
                    "UPCOMING".to_owned()
                } else {
                    v.duration_secs
                        .map(format_duration)
                        .unwrap_or_else(|| "--:--".to_owned())
                };
                let in_pl = store.is_video_in_any_playlist(&v.id);
                let thumb_url = v.thumbnail_url.clone();
                let blur_thumbs = distraction.blur_thumbnails;

                let row_container = if is_modern {
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .p_2()
                        .rounded_xl()
                        .bg(move || theme().card)
                } else {
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                };

                list_col = list_col.child(
                    row_container
                        .child(
                            button()
                                .flex_1()
                                .flex_row()
                                .items_center()
                                .gap_3()
                                .on_press(move || store.open_watch(v_watch.clone()))
                                .child(if is_modern {
                                    view()
                                        .w(move || {
                                            Length::from(px((128.0 * store.grid_scale_factor())
                                                .clamp(84.0, 240.0)))
                                        })
                                        .h(move || {
                                            Length::from(px(((128.0 * store.grid_scale_factor())
                                                .clamp(84.0, 240.0)
                                                * 9.0
                                                / 16.0)
                                                .round()))
                                        })
                                        .rounded_lg()
                                        .overflow_hidden()
                                        .relative()
                                        .bg(move || {
                                            theme()
                                                .color("video-stage")
                                                .unwrap_or_else(|| AdaptiveColor::from(black()))
                                        })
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
                                        .child(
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
                                                        .unwrap_or_else(|| {
                                                            AdaptiveColor::from(black())
                                                        })
                                                        .opacity(0.88)
                                                })
                                                .child(
                                                    text(dur)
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
                                        .into_element()
                                } else {
                                    ui_badge(dur, BadgeTone::Neutral).into_element()
                                })
                                .child(
                                    view()
                                        .flex_1()
                                        .gap_1()
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    text(title)
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .number_of_lines(2u32)
                                                        .text_color(move || {
                                                            theme().card_foreground
                                                        }),
                                                )
                                                .child(in_pl.then(|| {
                                                    ui_badge("Saved", BadgeTone::Success)
                                                })),
                                        )
                                        .child((!hide_uploader).then(|| {
                                            text(v.channel_name.clone())
                                                .text_xs()
                                                .text_color(move || theme().muted_foreground)
                                        })),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child((!hide_uploader).then(|| {
                                    ui_icon_button(
                                        IconId::Channels,
                                        "Open channel",
                                        ControlSize::Xs,
                                        || false,
                                        palette_fn,
                                        icon_mode_fn,
                                        move || {
                                            store.open_channel(cid.clone(), Some(cname.clone()));
                                        },
                                    )
                                }))
                                .child(ui_icon_button(
                                    IconId::PlayNext,
                                    "Play next in queue",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || store.play_next_insert(v_next.clone()),
                                ))
                                .child(ui_icon_button(
                                    IconId::Queue,
                                    "Add to queue",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || store.enqueue_video(v_queue.clone()),
                                ))
                                .child(ui_icon_button(
                                    IconId::Playlists,
                                    "Add to playlist",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || store.open_playlist_picker(v_pl.clone()),
                                ))
                                .child(ui_icon_button(
                                    IconId::CloseSmall,
                                    "Not interested",
                                    ControlSize::Xs,
                                    || false,
                                    palette_fn,
                                    icon_mode_fn,
                                    move || store.dismiss_video(vid_dismiss.clone()),
                                )),
                        ),
                );
            }
            list_col.into_element()
        }
    }
}

/// Renders the Subscribed Channels directory and full hierarchical Nested Folder tree manager.
pub(crate) fn channels_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    let new_folder_parent: Signal<Option<FolderId>> = signal(None);
    let editing_folder_id: Signal<Option<FolderId>> = signal(None);
    let rename_folder_draft: Signal<String> = signal(String::new());
    let reparenting_folder_id: Signal<Option<FolderId>> = signal(None);
    let assigning_channel_id: Signal<Option<ChannelId>> = signal(None);
    let confirm_unsub_channel: Signal<Option<ChannelId>> = signal(None);

    let profile_mgmt_locked = move || {
        store.settings.with(|s| s.parental.lock_profile_management)
            && store.parental_has_passphrase.get()
            && !store.parental_unlocked.get()
    };

    scroll().flex_1().child(
        view()
            .p_5()
            .gap_4()
            .child(ui_section_header(
                move || store.tr("nav.channels"),
                Some(SharedString::from(
                    "Organize subscriptions into hierarchical nested folders scoped to your active workspace profile.",
                )),
            ))
            // Nested Folder Creation & Tree Manager
            .child(
                ui_surface()
                    .gap_3()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                text(move || store.tr("folders.title"))
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().card_foreground),
                            )
                            .child(when(profile_mgmt_locked, || {
                                ui_badge("Locked by Parental Controls", BadgeTone::Warning)
                            })),
                    )
                    // Create root folder or nested subfolder bar
                    .child(when(
                        move || !profile_mgmt_locked(),
                        move || {
                            view()
                                .gap_2()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            ui_input(
                                                store.new_folder_name,
                                                "New folder or subfolder name...".to_owned(),
                                                move |_| {
                                                    let name =
                                                        store.new_folder_name.get_untracked();
                                                    let parent = new_folder_parent.get_untracked();
                                                    store.create_subfolder(parent, name);
                                                    store.new_folder_name.set(String::new());
                                                },
                                            )
                                            .flex_1(),
                                        )
                                        .child(ui_button(
                                            "Create Folder",
                                            ButtonVariant::Primary,
                                            ControlSize::Md,
                                            move || {
                                                let name = store.new_folder_name.get_untracked();
                                                let parent = new_folder_parent.get_untracked();
                                                store.create_subfolder(parent, name);
                                                store.new_folder_name.set(String::new());
                                            },
                                        )),
                                )
                                // Parent selector strip
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            text("Parent:")
                                                .text_xs()
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child(styled_filter_chip(
                                            store,
                                            "Root (Top Level)",
                                            move || new_folder_parent.get().is_none(),
                                            move || new_folder_parent.set(None),
                                        ))
                                        .child(dynamic(move || {
                                            let rows = store.folder_tree_rows();
                                            let current_parent = new_folder_parent.get();
                                            let mut strip = view().flex_row().flex_wrap().gap_1();
                                            for row in rows {
                                                let fid = row.folder.id.clone();
                                                let is_sel = current_parent.as_ref() == Some(&fid);
                                                let prefix = "  ".repeat(row.depth);
                                                let label = format!("{prefix}{}", row.folder.name);
                                                strip = strip.child(styled_filter_chip(
                                                    store,
                                                    SharedString::from(label),
                                                    move || is_sel,
                                                    move || {
                                                        new_folder_parent.set(Some(fid.clone()));
                                                    },
                                                ));
                                            }
                                            strip
                                        })),
                                )
                        },
                    ))
                    // Inline Rename Folder editor (kept outside tree dynamic so input retains focus)
                    .child(when(
                        move || editing_folder_id.with(Option::is_some) && !profile_mgmt_locked(),
                        move || {
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .p_2()
                                .rounded_md()
                                .bg(move || theme().secondary)
                                .border_1()
                                .border_color(move || theme().border)
                                .child(
                                    text("Rename folder:")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().secondary_foreground),
                                )
                                .child(
                                    ui_input(
                                        rename_folder_draft,
                                        "Folder name...".to_owned(),
                                        move |_| {
                                            if let Some(fid) = editing_folder_id.get_untracked() {
                                                store.rename_folder(
                                                    &fid,
                                                    rename_folder_draft.get_untracked(),
                                                );
                                                editing_folder_id.set(None);
                                            }
                                        },
                                    )
                                    .flex_1(),
                                )
                                .child(ui_button(
                                    "Save",
                                    ButtonVariant::Primary,
                                    ControlSize::Xs,
                                    move || {
                                        if let Some(fid) = editing_folder_id.get_untracked() {
                                            store.rename_folder(
                                                &fid,
                                                rename_folder_draft.get_untracked(),
                                            );
                                            editing_folder_id.set(None);
                                        }
                                    },
                                ))
                                .child(ui_button(
                                    "Cancel",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || editing_folder_id.set(None),
                                ))
                        },
                    ))
                    // Hierarchical Folder Tree Rows
                    .child(dynamic(move || {
                        let rows = store.folder_tree_rows();
                        if rows.is_empty() {
                            return text(
                                "No folders yet. Create a folder above to group your channels.",
                            )
                            .text_xs()
                            .text_color(move || theme().muted_foreground)
                            .into_element();
                        }
                        let locked = profile_mgmt_locked();
                        let selected = store.selected_folder_id.get();
                        let reparenting = reparenting_folder_id.get();
                        let subs = store.subscriptions.get();
                        let memberships = store.channel_folder_memberships.get();

                        let mut tree_col = view().gap_2();
                        for row in &rows {
                            let FolderTreeRow { folder, depth } = row;
                            let fid = folder.id.clone();
                            let fid_open = fid.clone();
                            let fid_sub = fid.clone();
                            let fid_ren = fid.clone();
                            let fid_rep = fid.clone();
                            let fid_del = fid.clone();
                            let fname_ren = folder.name.clone();
                            let is_selected = selected.as_ref() == Some(&fid);
                            let is_reparenting = reparenting.as_ref() == Some(&fid);
                            let indent_px = (*depth as f32) * 20.0;

                            let channel_count = subs
                                .iter()
                                .filter(|s| {
                                    s.folder_id.as_ref() == Some(&fid)
                                        || memberships
                                            .get(s.channel_id.as_str())
                                            .is_some_and(|m| m.contains(&fid))
                                })
                                .count();

                            let mut row_box = view().pl(px(indent_px)).gap_1().child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(move || {
                                        if is_selected {
                                            theme().primary
                                        } else {
                                            theme().border
                                        }
                                    })
                                    .bg(move || {
                                        if is_selected {
                                            theme().accent
                                        } else {
                                            theme().background
                                        }
                                    })
                                    .child(
                                        button()
                                            .flex_1()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .on_press(move || {
                                                store.selected_folder_id.set(Some(fid_open.clone()));
                                                store.navigate(AppRoute::Subscriptions);
                                            })
                                            .child(icon_svg(
                                                IconId::Folder,
                                                palette_fn,
                                                if is_selected {
                                                    "primary"
                                                } else {
                                                    "muted-foreground"
                                                },
                                                16.0,
                                            ))
                                            .child(
                                                text(folder.name.clone())
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || theme().foreground),
                                            )
                                            .child(ui_badge(
                                                format!("{channel_count} ch"),
                                                BadgeTone::Neutral,
                                            )),
                                    )
                                    .child((!locked).then(|| {
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .child(ui_button(
                                                "+ Subfolder",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || {
                                                    new_folder_parent.set(Some(fid_sub.clone()));
                                                },
                                            ))
                                            .child(ui_button(
                                                "Rename",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || {
                                                    rename_folder_draft.set(fname_ren.clone());
                                                    editing_folder_id.set(Some(fid_ren.clone()));
                                                },
                                            ))
                                            .child(ui_button(
                                                if is_reparenting {
                                                    "Cancel Move"
                                                } else {
                                                    "Move"
                                                },
                                                ButtonVariant::Outline,
                                                ControlSize::Xs,
                                                move || {
                                                    if is_reparenting {
                                                        reparenting_folder_id.set(None);
                                                    } else {
                                                        reparenting_folder_id
                                                            .set(Some(fid_rep.clone()));
                                                    }
                                                },
                                            ))
                                            .child(ui_icon_button(
                                                IconId::Trash,
                                                "Delete folder",
                                                ControlSize::Xs,
                                                || false,
                                                palette_fn,
                                                icon_mode_fn,
                                                move || store.delete_folder(&fid_del),
                                            ))
                                    })),
                            );

                            if is_reparenting && !locked {
                                let fid_root = fid.clone();
                                let mut targets = view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .bg(move || theme().secondary)
                                    .child(
                                        text("Move under:")
                                            .text_xs()
                                            .text_color(move || theme().secondary_foreground),
                                    )
                                    .child(ui_button(
                                        "Root (Top Level)",
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || {
                                            store.reparent_folder(&fid_root, None);
                                            reparenting_folder_id.set(None);
                                        },
                                    ));
                                for candidate in &rows {
                                    if candidate.folder.id == fid {
                                        continue;
                                    }
                                    let fid_child = fid.clone();
                                    let target_parent = candidate.folder.id.clone();
                                    targets = targets.child(ui_button(
                                        SharedString::from(candidate.folder.name.clone()),
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || {
                                            store.reparent_folder(
                                                &fid_child,
                                                Some(target_parent.clone()),
                                            );
                                            reparenting_folder_id.set(None);
                                        },
                                    ));
                                }
                                row_box = row_box.child(targets);
                            }

                            tree_col = tree_col.child(row_box);
                        }
                        tree_col.into_element()
                    })),
            )
            // Subscribed channels directory with multi-folder assignment & unsubscribe confirmation
            .child(
                view().gap_2().child(each(
                    move || store.subscriptions.get(),
                    |s: &Subscription| s.channel_id.as_str().to_owned(),
                    move |sub_sig, _| {
                        let hide_unsub = move || {
                            store.settings.with(|s| s.parental.hide_unsubscribe_button)
                                && !store.parental_unlocked.get()
                        };
                        view()
                            .gap_2()
                            .p_3()
                            .rounded_xl()
                            .border_1()
                            .border_color(move || {
                                if store.ui_layout_style() == UiLayoutStyle::CinemaModern {
                                    AdaptiveColor::TRANSPARENT
                                } else {
                                    theme().border
                                }
                            })
                            .bg(move || theme().card)
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        button()
                                            .flex_1()
                                            .flex_row()
                                            .items_center()
                                            .gap_3()
                                            .on_press(move || {
                                                let sub = sub_sig.get_untracked();
                                                store.open_channel(
                                                    sub.channel_id,
                                                    Some(sub.channel_name),
                                                );
                                            })
                                            .child(ui_icon(
                                                IconId::Channels,
                                                palette_fn,
                                                icon_mode_fn,
                                                "primary",
                                                || 20.0,
                                            ))
                                            .child(
                                                view()
                                                    .gap_1()
                                                    .child(
                                                        text(move || {
                                                            SharedString::from(
                                                                sub_sig.get().channel_name,
                                                            )
                                                        })
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(move || {
                                                            theme().card_foreground
                                                        }),
                                                    )
                                                    .child(
                                                        text(move || {
                                                            SharedString::from(
                                                                sub_sig
                                                                    .get()
                                                                    .channel_id
                                                                    .as_str()
                                                                    .to_owned(),
                                                            )
                                                        })
                                                        .text_xs()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(when(
                                                move || {
                                                    !profile_mgmt_locked()
                                                        && !store.folders.with(Vec::is_empty)
                                                },
                                                move || {
                                                    ui_button(
                                                        "Folders",
                                                        ButtonVariant::Secondary,
                                                        ControlSize::Sm,
                                                        move || {
                                                            let cid = sub_sig.with_untracked(|s| {
                                                                s.channel_id.clone()
                                                            });
                                                            assigning_channel_id.update(|cur| {
                                                                if cur.as_ref() == Some(&cid) {
                                                                    *cur = None;
                                                                } else {
                                                                    *cur = Some(cid);
                                                                }
                                                            });
                                                        },
                                                    )
                                                },
                                            ))
                                            .child(when(
                                                move || !hide_unsub(),
                                                move || {
                                                    dynamic(move || {
                                                        let sub = sub_sig.get();
                                                        let cid = sub.channel_id.clone();
                                                        let cname = sub.channel_name.clone();
                                                        let confirming =
                                                            confirm_unsub_channel.get().as_ref()
                                                                == Some(&cid);
                                                        if confirming {
                                                            let cid_ok = cid.clone();
                                                            let cname_ok = cname.clone();
                                                            view()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap_1()
                                                                .child(ui_button(
                                                                    "Confirm Unsubscribe",
                                                                    ButtonVariant::Danger,
                                                                    ControlSize::Sm,
                                                                    move || {
                                                                        confirm_unsub_channel
                                                                            .set(None);
                                                                        store.toggle_subscription(
                                                                            cid_ok.clone(),
                                                                            cname_ok.clone(),
                                                                        );
                                                                    },
                                                                ))
                                                                .child(ui_button(
                                                                    "Cancel",
                                                                    ButtonVariant::Ghost,
                                                                    ControlSize::Sm,
                                                                    move || {
                                                                        confirm_unsub_channel
                                                                            .set(None);
                                                                    },
                                                                ))
                                                                .into_element()
                                                        } else {
                                                            ui_button(
                                                                "Unsubscribe",
                                                                ButtonVariant::Outline,
                                                                ControlSize::Sm,
                                                                move || {
                                                                    let needs_confirm = store
                                                                        .settings
                                                                        .with_untracked(|s| {
                                                                            s.subscriptions
                                                                                .confirm_before_unsubscribe
                                                                        });
                                                                    if needs_confirm {
                                                                        confirm_unsub_channel.set(
                                                                            Some(cid.clone()),
                                                                        );
                                                                    } else {
                                                                        store.toggle_subscription(
                                                                            cid.clone(),
                                                                            cname.clone(),
                                                                        );
                                                                    }
                                                                },
                                                            )
                                                            .into_element()
                                                        }
                                                    })
                                                },
                                            )),
                                    ),
                            )
                            // Assigned folder badges & multi-folder assignment picker
                            .child(dynamic(move || {
                                let sub = sub_sig.get();
                                let cid = sub.channel_id.clone();
                                let is_editing = assigning_channel_id.get().as_ref() == Some(&cid);
                                let rows = store.folder_tree_rows();
                                let assigned: HashSet<FolderId> = {
                                    let mut set = HashSet::new();
                                    if let Some(ref fid) = sub.folder_id {
                                        set.insert(fid.clone());
                                    }
                                    store.channel_folder_memberships.with(|m| {
                                        if let Some(list) = m.get(cid.as_str()) {
                                            for fid in list {
                                                set.insert(fid.clone());
                                            }
                                        }
                                    });
                                    set
                                };

                                if !is_editing && assigned.is_empty() {
                                    return None;
                                }

                                let mut strip = view().flex_row().flex_wrap().items_center().gap_1();
                                if is_editing {
                                    strip = strip.child(
                                        text("Assign to folders:")
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    );
                                    for row in rows {
                                        let fid = row.folder.id.clone();
                                        let cid_act = cid.clone();
                                        let is_in = assigned.contains(&fid);
                                        let indent = "  ".repeat(row.depth);
                                        let label = format!("{indent}{}", row.folder.name);
                                        strip = strip.child(styled_filter_chip(
                                            store,
                                            SharedString::from(label),
                                            move || is_in,
                                            move || {
                                                if is_in {
                                                    store
                                                        .remove_channel_from_folder(&cid_act, &fid);
                                                } else {
                                                    store.assign_channel_to_folder(&cid_act, &fid);
                                                }
                                            },
                                        ));
                                    }
                                } else {
                                    for row in rows {
                                        if assigned.contains(&row.folder.id) {
                                            let fid = row.folder.id.clone();
                                            let cid_rem = cid.clone();
                                            strip = strip.child(ui_button(
                                                SharedString::from(format!(
                                                    "{} x",
                                                    row.folder.name
                                                )),
                                                ButtonVariant::Secondary,
                                                ControlSize::Xs,
                                                move || {
                                                    store.remove_channel_from_folder(
                                                        &cid_rem, &fid,
                                                    );
                                                },
                                            ));
                                        }
                                    }
                                }
                                Some(strip)
                            }))
                    },
                )),
            ),
    )
}

/// Renders the live Explore view (`Trending` / `Popular`, category tabs, active Region badge).
pub(crate) fn explore_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();

    scroll().flex_1().child(
        view()
            .p_5()
            .gap_4()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(ui_section_header(
                        move || store.tr("nav.explore"),
                        Some(SharedString::from(
                            "Live regional Trending and Popular feeds fetched privately with zero account tracking.",
                        )),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(ui_badge(
                                move || {
                                    let reg = store.settings.with(|s| {
                                        let r = s.general.region.trim();
                                        if r.is_empty() {
                                            "US".to_owned()
                                        } else {
                                            r.to_ascii_uppercase()
                                        }
                                    });
                                    SharedString::from(format!("Region: {reg}"))
                                },
                                BadgeTone::Primary,
                            ))
                            .child(ui_button(
                                "Region Settings",
                                ButtonVariant::Outline,
                                ControlSize::Xs,
                                move || store.open_settings(SettingsCategory::General),
                            ))
                            .child(ui_button(
                                move || store.tr("common.refresh"),
                                ButtonVariant::Secondary,
                                ControlSize::Sm,
                                move || store.refresh_explore(),
                            )),
                    ),
            )
            // Trending / Popular switcher + Category tabs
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
                            .child(styled_filter_chip(
                                store,
                                "Trending",
                                move || store.explore_tab.get() == ExploreTab::Trending,
                                move || store.set_explore_tab(ExploreTab::Trending),
                            ))
                            .child(styled_filter_chip(
                                store,
                                "Popular",
                                move || store.explore_tab.get() == ExploreTab::Popular,
                                move || store.set_explore_tab(ExploreTab::Popular),
                            )),
                    )
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .children(ExploreCategory::ALL.into_iter().map(move |cat| {
                                styled_filter_chip(
                                    store,
                                    cat.label(),
                                    move || store.explore_category.get() == cat,
                                    move || store.set_explore_category(cat),
                                )
                            })),
                    ),
            )
            .child(dynamic(move || {
                store.explore_error.get().map(|err| {
                    view()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || theme().destructive)
                        .bg(move || theme().card)
                        .child(
                            text(format!("Explore error: {err}"))
                                .text_xs()
                                .text_color(move || theme().destructive),
                        )
                })
            }))
            .child(dynamic(move || {
                if store.explore_loading.get() {
                    return ui_empty_state(
                        IconId::Refresh,
                        move || store.tr("explore.loading"),
                        "Fetching regional discovery videos via pure-Rust extraction...",
                        palette_fn,
                    )
                    .into_element();
                }

                let selected_cat = store.explore_category.get();
                let layout_style = store.ui_layout_style();
                let distraction = store.settings.with(|s| s.distraction.clone());
                let items: Vec<VideoSummary> = store
                    .explore_items
                    .get()
                    .into_iter()
                    .filter(|v| store.should_show_video(v, FilterSurface::SubscriptionsFeed))
                    .collect();

                if items.is_empty() {
                    if selected_cat != ExploreCategory::All {
                        let cat_label = selected_cat.label();
                        return view()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .child(ui_empty_state(
                                IconId::Explore,
                                format!("No {cat_label} videos returned for this region"),
                                "Try refreshing, exploring the category hashtag, or switching back to All.",
                                palette_fn,
                            ))
                            .child(
                                view()
                                    .flex_row()
                                    .gap_2()
                                    .child(ui_button(
                                        format!("Explore #{cat_label}"),
                                        ButtonVariant::Primary,
                                        ControlSize::Md,
                                        move || store.open_hashtag(cat_label.to_owned()),
                                    ))
                                    .child(ui_button(
                                        "Show All",
                                        ButtonVariant::Outline,
                                        ControlSize::Md,
                                        move || store.set_explore_category(ExploreCategory::All),
                                    )),
                            )
                            .into_element();
                    }
                    return ui_empty_state(
                        IconId::Explore,
                        move || store.tr("explore.empty_title"),
                        move || store.tr("explore.empty_hint"),
                        palette_fn,
                    )
                    .into_element();
                }

                let mut grid = view().flex_row().flex_wrap().gap_5();
                for video in items {
                    grid = grid.child(render_video_card(store, video, layout_style, &distraction));
                }
                grid.into_element()
            })),
    )
}

/// Renders live Global Search results with pagination (`Load More`), Saved Searches strip,
/// recent search chips, DeArrow card branding, and `76 px` Channel / Remote Playlist rows.
pub(crate) fn search_results_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();

    scroll().flex_1().child(
        view()
            .p_5()
            .gap_4()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(ui_section_header(
                        move || {
                            let q = store.search_results.with(|r| r.query.clone());
                            SharedString::from(if q.is_empty() {
                                "Search".to_owned()
                            } else {
                                format!("Search results for \"{q}\"")
                            })
                        },
                        Some(store.tr("search.live_subtitle")),
                    ))
                    .child(dynamic(move || {
                        if store.ui_layout_style() == UiLayoutStyle::CinemaModern {
                            ui_soft_pill_button("Save Current Search", move || {
                                store.save_current_search();
                            })
                            .into_element()
                        } else {
                            ui_button(
                                "Save Current Search",
                                ButtonVariant::Secondary,
                                ControlSize::Sm,
                                move || store.save_current_search(),
                            )
                            .into_element()
                        }
                    })),
            )
            // Saved Searches strip (persisted in SQLite v3)
            .child(when(
                move || store.saved_searches.with(|list| !list.is_empty()),
                move || {
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(icon_svg(IconId::Star, palette_fn, "primary", 14.0))
                                .child(
                                    text("Saved:")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().muted_foreground),
                                ),
                        )
                        .child(dynamic(move || {
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for saved in store.saved_searches.get() {
                                let sid_run = saved.id.clone();
                                let sid_del = saved.id.clone();
                                row = row.child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .rounded_full()
                                        .bg(move || theme().secondary)
                                        .child(ui_button(
                                            SharedString::from(saved.label),
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.run_saved_search(&sid_run),
                                        ))
                                        .child(
                                            button()
                                                .accessibility_label("Remove saved search")
                                                .on_press(move || store.delete_saved_search(&sid_del))
                                                .px_2()
                                                .py_1()
                                                .rounded_full()
                                                .hover(|s| s.bg(move || theme().accent))
                                                .child(icon_svg(
                                                    IconId::CloseSmall,
                                                    palette_fn,
                                                    "muted-foreground",
                                                    12.0,
                                                )),
                                        ),
                                );
                            }
                            row
                        }))
                },
            ))
            // Recent search history chips
            .child(when(
                move || store.search_history.with(|h| !h.is_empty()),
                move || {
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            text("Recent:")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(dynamic(move || {
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for entry in store.search_history.get().into_iter().take(6) {
                                let q = entry.query.clone();
                                row = row.child(ui_button(
                                    SharedString::from(entry.query),
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || store.execute_search(&q),
                                ));
                            }
                            row
                        }))
                        .child(ui_button(
                            "Clear",
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || store.clear_search_history(),
                        ))
                },
            ))
            // Optional network/extraction error banner
            .child(dynamic(move || {
                store.search_error.get().map(|err| {
                    view()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || theme().destructive)
                        .bg(move || theme().card)
                        .child(
                            text(format!("Search warning: {err}"))
                                .text_xs()
                                .text_color(move || theme().destructive),
                        )
                })
            }))
            // Instant local recall (< 5 ms) + live loading indicator or heterogeneous results
            .child(dynamic(move || {
                let searching = store.is_searching.get();
                let results = store.search_results.get();
                let has_more = results.continuation.is_some();
                let loading_more = store.search_loading_more.get();
                let layout_style = store.ui_layout_style();
                let is_modern = layout_style == UiLayoutStyle::CinemaModern;

                if searching && results.items.is_empty() {
                    return ui_empty_state(
                        IconId::Search,
                        move || store.tr("search.loading"),
                        "Querying live results via pure-Rust extraction...",
                        palette_fn,
                    )
                    .into_element();
                }

                if results.items.is_empty() {
                    return ui_empty_state(
                        IconId::Search,
                        "No matching videos or channels found",
                        "Try broader keywords, adjust the search filters above, or paste a direct video URL to watch immediately.",
                        palette_fn,
                    )
                    .into_element();
                }

                let distraction = store.settings.with(|s| s.distraction.clone());
                let hide_subs = distraction.hide_subscriber_counts;
                let subs = store.subscriptions.get();
                let mut container = view().gap_4();
                if searching {
                    container = container.child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(move || theme().secondary)
                            .child(icon_svg(
                                IconId::Refresh,
                                palette_fn,
                                "secondary-foreground",
                                14.0,
                            ))
                            .child(
                                text("Showing instant local matches - fetching live results...")
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().secondary_foreground),
                            ),
                    );
                }
                let mut cards = view().flex_row().flex_wrap().gap_5();
                let mut has_videos = false;

                for item in results.items {
                    match item {
                        SearchResultItem::Video(v) => {
                            if !store.should_show_video(&v, FilterSurface::SearchResults) {
                                continue;
                            }
                            has_videos = true;
                            cards =
                                cards.child(render_video_card(store, v, layout_style, &distraction));
                        }
                        SearchResultItem::Channel(ch) => {
                            let cid = ch.id.clone();
                            let cname = ch.name.clone();
                            let cid_sub = cid.clone();
                            let cname_sub = cname.clone();
                            let is_sub = subs.iter().any(|s| s.channel_id == cid);
                            let initial = ch
                                .name
                                .chars()
                                .next()
                                .map(|c| c.to_uppercase().to_string())
                                .unwrap_or_else(|| "C".to_owned());
                            let mut meta_parts = Vec::new();
                            if let Some(h) = ch.handle.as_deref() {
                                meta_parts.push(h.to_owned());
                            }
                            if !hide_subs
                                && let Some(sc) = ch.subscriber_count
                            {
                                meta_parts.push(format!(
                                    "{} subscribers",
                                    format_compact_count(sc)
                                ));
                            }
                            let meta_line = meta_parts.join(" | ");
                            let avatar_url = ch.avatar_url.clone();

                            let ch_card = if is_modern {
                                view().rounded_xl().bg(move || theme().card).p_4()
                            } else {
                                ui_surface()
                            };

                            container = container.child(
                                ch_card
                                    .min_h(px(76.0))
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap_3()
                                            .child(
                                                view()
                                                    .w(px(52.0))
                                                    .h(px(52.0))
                                                    .rounded_full()
                                                    .bg(move || theme().muted)
                                                    .overflow_hidden()
                                                    .relative()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        text(initial)
                                                            .text_base()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(move || {
                                                                theme().muted_foreground
                                                            }),
                                                    )
                                                    .child(avatar_url.map(|url| {
                                                        image(url)
                                                            .absolute()
                                                            .inset_0()
                                                            .w_full()
                                                            .h_full()
                                                            .object_fit(ResizeMode::Cover)
                                                    })),
                                            )
                                            .child(
                                                view()
                                                    .gap_1()
                                                    .child(
                                                        view()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                text(ch.name)
                                                                    .text_sm()
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(move || {
                                                                        theme().card_foreground
                                                                    }),
                                                            )
                                                            .child(ch.is_verified.then(|| {
                                                                icon_svg(
                                                                    IconId::Check,
                                                                    palette_fn,
                                                                    "icon-emerald",
                                                                    14.0,
                                                                )
                                                            }))
                                                            .child(ui_badge(
                                                                "Channel",
                                                                BadgeTone::Primary,
                                                            )),
                                                    )
                                                    .child((!meta_line.is_empty()).then(|| {
                                                        text(meta_line)
                                                            .text_xs()
                                                            .tabular_nums()
                                                            .text_color(move || {
                                                                theme().muted_foreground
                                                            })
                                                    })),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .child(if is_modern {
                                                if is_sub {
                                                    ui_soft_pill_button("Subscribed", move || {
                                                        store.toggle_subscription(
                                                            cid_sub.clone(),
                                                            cname_sub.clone(),
                                                        );
                                                    })
                                                    .into_element()
                                                } else {
                                                    ui_solid_pill_button(
                                                        "Subscribe",
                                                        false,
                                                        move || {
                                                            store.toggle_subscription(
                                                                cid_sub.clone(),
                                                                cname_sub.clone(),
                                                            );
                                                        },
                                                    )
                                                    .into_element()
                                                }
                                            } else {
                                                ui_button(
                                                    if is_sub { "Subscribed" } else { "Subscribe" },
                                                    if is_sub {
                                                        ButtonVariant::Outline
                                                    } else {
                                                        ButtonVariant::Primary
                                                    },
                                                    ControlSize::Sm,
                                                    move || {
                                                        store.toggle_subscription(
                                                            cid_sub.clone(),
                                                            cname_sub.clone(),
                                                        );
                                                    },
                                                )
                                                .into_element()
                                            })
                                            .child(if is_modern {
                                                ui_soft_pill_button("Open Channel", move || {
                                                    store.open_channel(
                                                        cid.clone(),
                                                        Some(cname.clone()),
                                                    );
                                                })
                                                .into_element()
                                            } else {
                                                ui_button(
                                                    "Open Channel",
                                                    ButtonVariant::Secondary,
                                                    ControlSize::Sm,
                                                    move || {
                                                        store.open_channel(
                                                            cid.clone(),
                                                            Some(cname.clone()),
                                                        );
                                                    },
                                                )
                                                .into_element()
                                            }),
                                    ),
                            );
                        }
                        SearchResultItem::Playlist(pl) => {
                            let pid = pl.id.clone();
                            let pl_card = if is_modern {
                                view().rounded_xl().bg(move || theme().card).p_4()
                            } else {
                                ui_surface()
                            };
                            container = container.child(
                                pl_card
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        view()
                                            .gap_1()
                                            .child(
                                                text(pl.title)
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().card_foreground),
                                            )
                                            .child(ui_badge(
                                                format!("{} videos", pl.item_count),
                                                BadgeTone::Neutral,
                                            )),
                                    )
                                    .child(if is_modern {
                                        ui_soft_pill_button("Open Playlist", move || {
                                            store.open_remote_playlist(pid.clone());
                                        })
                                        .into_element()
                                    } else {
                                        ui_button(
                                            "Open Playlist",
                                            ButtonVariant::Secondary,
                                            ControlSize::Sm,
                                            move || store.open_remote_playlist(pid.clone()),
                                        )
                                        .into_element()
                                    }),
                            );
                        }
                    }
                }

                if has_videos {
                    container = container.child(cards);
                }

                if has_more {
                    container = container.child(view().w_full().items_center().py_3().child(
                        if is_modern {
                            ui_soft_pill_button(
                                if loading_more {
                                    "Loading more results..."
                                } else {
                                    "Load More"
                                },
                                move || store.load_more_search_results(),
                            )
                            .into_element()
                        } else {
                            ui_button(
                                if loading_more {
                                    "Loading more results..."
                                } else {
                                    "Load More"
                                },
                                ButtonVariant::Secondary,
                                ControlSize::Md,
                                move || store.load_more_search_results(),
                            )
                            .into_element()
                        },
                    ));
                }

                container.into_element()
            })),
    )
}

/// Renders the live Hashtag exploration feed (`AppRoute::Hashtag(tag)`).
pub(crate) fn hashtag_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();

    scroll().flex_1().child(
        view()
            .p_5()
            .gap_4()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(icon_svg(IconId::Hash, palette_fn, "primary", 22.0))
                            .child(ui_section_header(
                                move || {
                                    let tag = store.active_hashtag.get();
                                    SharedString::from(format!("#{}", tag.trim_start_matches('#')))
                                },
                                Some(SharedString::from(
                                    "Live hashtag video feed fetched directly via InnerTube.",
                                )),
                            )),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(ui_button(
                                "Search as Query",
                                ButtonVariant::Outline,
                                ControlSize::Sm,
                                move || {
                                    let tag = store.active_hashtag.get_untracked();
                                    if !tag.is_empty() {
                                        store.execute_search(&format!("#{tag}"));
                                    }
                                },
                            ))
                            .child(ui_button(
                                move || store.tr("common.refresh"),
                                ButtonVariant::Secondary,
                                ControlSize::Sm,
                                move || {
                                    let tag = store.active_hashtag.get_untracked();
                                    if !tag.is_empty() {
                                        store.open_hashtag(tag);
                                    }
                                },
                            )),
                    ),
            )
            .child(dynamic(move || {
                let loading = store.hashtag_loading.get();
                let layout_style = store.ui_layout_style();
                let distraction = store.settings.with(|s| s.distraction.clone());
                let videos: Vec<VideoSummary> = store
                    .hashtag_videos
                    .get()
                    .into_iter()
                    .filter(|v| store.should_show_video(v, FilterSurface::SearchResults))
                    .collect();

                if loading && videos.is_empty() {
                    return ui_empty_state(
                        IconId::Refresh,
                        "Loading hashtag videos...",
                        "Fetching live uploads tagged with this topic...",
                        palette_fn,
                    )
                    .into_element();
                }

                if videos.is_empty() {
                    return ui_empty_state(
                        IconId::Hash,
                        "No videos found for this hashtag",
                        "Try refreshing or searching the tag directly from the omnibar.",
                        palette_fn,
                    )
                    .into_element();
                }

                let mut grid = view().flex_row().flex_wrap().gap_5();
                for video in videos {
                    grid = grid.child(render_video_card(store, video, layout_style, &distraction));
                }
                grid.into_element()
            })),
    )
}

pub(crate) fn render_video_card(
    store: AppStore,
    video: VideoSummary,
    layout_style: UiLayoutStyle,
    distraction: &DistractionSettings,
) -> View {
    if layout_style == UiLayoutStyle::CinemaModern {
        return render_cinema_modern_video_card(store, video, distraction);
    }

    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    let dearrow = store.dearrow_for_video(&video.id);
    let (da_titles_on, da_thumbs_on, hide_uploader) = store.settings.with_untracked(|s| {
        (
            s.enrichment.dearrow_titles_enabled,
            s.enrichment.dearrow_thumbnails_enabled,
            s.parental.hide_uploader_names && !store.parental_unlocked.get_untracked(),
        )
    });
    let dearrow_title = dearrow
        .as_ref()
        .filter(|_| da_titles_on)
        .and_then(|d| d.title.as_deref());
    let dearrow_thumb = dearrow
        .as_ref()
        .filter(|_| da_thumbs_on)
        .and_then(|d| d.thumbnail_url.as_deref());
    let watched_ratio = store.video_watch_progress_ratio(&video.id).unwrap_or(0.0);
    let in_playlist = store.is_video_in_any_playlist(&video.id);

    let v_watch = video.clone();
    let v_tab = video.clone();
    let v_queue = video.clone();
    let v_book = video.clone();
    let v_next = video.clone();
    let v_pl = video.clone();
    let v_watched = video.clone();
    let vid_copy = video.id.clone();
    let vid_dismiss = video.id.clone();
    let vid_hover = video.id.clone();
    let cid = video.channel_id.clone();
    let cid_hide = video.channel_id.clone();
    let cname = video.channel_name.clone();

    ui_video_card_rich(
        &video,
        distraction,
        palette_fn,
        icon_mode_fn,
        UiVideoCardCallbacks {
            on_watch: Box::new(move || store.open_watch(v_watch.clone())),
            on_open_tab: Box::new(move || {
                store.open_tab(
                    AppRoute::Watch(v_tab.id.clone()),
                    Some(v_tab.title.clone()),
                    false,
                );
            }),
            on_add_queue: Box::new(move || store.enqueue_video(v_queue.clone())),
            on_bookmark: Box::new(move || store.quick_bookmark(v_book.clone())),
            on_open_channel: Box::new(move || store.open_channel(cid.clone(), Some(cname.clone()))),
            on_hover_change: Some(Box::new(move |hovered| {
                if hovered {
                    store.schedule_hover_prefetch(vid_hover.clone());
                } else {
                    store.cancel_hover_prefetch();
                }
            })),
        },
        UiVideoCardExtras {
            watched_progress_ratio: watched_ratio,
            dearrow_title,
            dearrow_thumbnail_url: dearrow_thumb,
            in_playlist,
            hide_uploader_name: hide_uploader,
            card_width_px: Some(Box::new(move || store.grid_card_width_px(284.0))),
            on_play_next: Some(Box::new(move || store.play_next_insert(v_next.clone()))),
            on_add_to_playlist: Some(Box::new(move || store.open_playlist_picker(v_pl.clone()))),
            on_copy_url: Some(Box::new(move || store.copy_share_url(&vid_copy, None))),
            on_toggle_watched: Some(Box::new(move || store.toggle_video_watched(&v_watched))),
            on_dismiss: Some(Box::new(move || store.dismiss_video(vid_dismiss.clone()))),
            on_hide_channel: Some(Box::new(move || store.hide_channel(cid_hide.clone()))),
        },
    )
}

/// Airy borderless `CinemaModern` video card: `rounded-xl` `16:9` thumbnail with dark
/// bottom-right duration pill, circular channel avatar + bold 2-line title below thumbnail,
/// hover stream prefetch, and sleek context menu popover.
fn render_cinema_modern_video_card(
    store: AppStore,
    video: VideoSummary,
    distraction: &DistractionSettings,
) -> View {
    let palette_fn = move || store.current_palette();
    let menu_open = signal(false);

    let dearrow = store.dearrow_for_video(&video.id);
    let (da_titles_on, da_thumbs_on, hide_uploader) = store.settings.with_untracked(|s| {
        (
            s.enrichment.dearrow_titles_enabled,
            s.enrichment.dearrow_thumbnails_enabled,
            s.parental.hide_uploader_names && !store.parental_unlocked.get_untracked(),
        )
    });
    let dearrow_title = dearrow
        .as_ref()
        .filter(|_| da_titles_on)
        .and_then(|d| d.title.as_deref());
    let dearrow_thumb = dearrow
        .as_ref()
        .filter(|_| da_thumbs_on)
        .and_then(|d| d.thumbnail_url.as_deref());
    let has_dearrow = dearrow_title.is_some() || dearrow_thumb.is_some();

    let raw_title = dearrow_title.unwrap_or(video.title.as_str());
    let display_title =
        SharedString::from(format_display_title(raw_title, distraction.calm_titles));
    let channel_label = SharedString::from(video.channel_name.clone());
    let channel_initial = video
        .channel_name
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "C".to_owned());
    let watched_ratio = store
        .video_watch_progress_ratio(&video.id)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let in_playlist = store.is_video_in_any_playlist(&video.id);
    let blur_thumbs = distraction.blur_thumbnails;
    let thumb_url = dearrow_thumb
        .map(str::to_owned)
        .or_else(|| video.thumbnail_url.clone());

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

    let v_watch = video.clone();
    let v_tab = video.clone();
    let v_queue = video.clone();
    let v_book = video.clone();
    let v_next = video.clone();
    let v_pl = video.clone();
    let v_watched = video.clone();
    let vid_copy = video.id.clone();
    let vid_dismiss = video.id.clone();
    let vid_hover = video.id.clone();
    let cid_avatar = video.channel_id.clone();
    let cname_avatar = video.channel_name.clone();
    let cid_name = video.channel_id.clone();
    let cname_name = video.channel_name.clone();
    let cid_hide = video.channel_id.clone();

    let is_short = video.kind == FeedKind::Shorts;
    let base_w = if is_short { 196.0_f32 } else { 292.0_f32 };
    let aspect = if is_short {
        1.45_f32
    } else {
        9.0_f32 / 16.0_f32
    };

    view()
        .w(move || Length::from(px(store.grid_card_width_px(base_w))))
        .gap_2()
        .on_mouse_enter(move |_: &MouseEvent| {
            store.schedule_hover_prefetch(vid_hover.clone());
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            store.cancel_hover_prefetch();
        })
        // Borderless rounded-xl thumbnail (16:9 for videos/live, portrait for Shorts)
        .child(
            button()
                .accessibility_label(display_title.clone())
                .on_press(move || store.open_watch(v_watch.clone()))
                .w_full()
                .h(move || Length::from(px((store.grid_card_width_px(base_w) * aspect).round())))
                .rounded_xl()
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
                        .child(icon_svg(IconId::Play, palette_fn, "hud-muted", 30.0)),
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
                                    .opacity(0.88)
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
                .child((watched_ratio > 0.01).then(move || {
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
                        .child(view().h_full().w(relative(watched_ratio)).bg(move || {
                            theme()
                                .color("progress-watched")
                                .unwrap_or_else(|| theme().primary)
                        }))
                })),
        )
        // Airy metadata row: circular avatar + bold 2-line title + borderless menu button
        .child(
            view()
                .flex_row()
                .items_start()
                .gap_3()
                .px_1()
                .child((!hide_uploader).then(|| {
                    button()
                        .accessibility_label(channel_label.clone())
                        .on_press(move || {
                            store.open_channel(cid_avatar.clone(), Some(cname_avatar.clone()));
                        })
                        .w(px(34.0))
                        .h(px(34.0))
                        .rounded_full()
                        .bg(move || theme().secondary)
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(move || theme().accent))
                        .child(
                            text(channel_initial)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().secondary_foreground),
                        )
                }))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1()
                        .child(
                            text(display_title)
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .number_of_lines(2u32)
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child((!hide_uploader).then(|| {
                                    button()
                                        .on_press(move || {
                                            store.open_channel(
                                                cid_name.clone(),
                                                Some(cname_name.clone()),
                                            );
                                        })
                                        .rounded_sm()
                                        .hover(|s| s.bg(move || theme().accent))
                                        .child(
                                            text(channel_label)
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
                        ),
                )
                .child(ui_borderless_icon_tooltip_button(
                    IconId::More,
                    "More actions",
                    move || menu_open.get(),
                    false,
                    palette_fn,
                    move || menu_open.update(|o| *o = !*o),
                )),
        )
        // Floating soft popover actions menu when opened
        .child(when(
            move || menu_open.get(),
            move || {
                let v_next = v_next.clone();
                let v_queue = v_queue.clone();
                let v_pl = v_pl.clone();
                let v_book = v_book.clone();
                let v_tab = v_tab.clone();
                let vid_copy = vid_copy.clone();
                let v_watched = v_watched.clone();
                let vid_dismiss = vid_dismiss.clone();
                let cid_hide = cid_hide.clone();

                view()
                    .p_2()
                    .gap_1()
                    .rounded_xl()
                    .border_1()
                    .border_color(move || theme().border)
                    .bg(move || theme().popover)
                    .child(modern_menu_row("Play Next in Queue", move || {
                        store.play_next_insert(v_next.clone());
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Add to Queue", move || {
                        store.enqueue_video(v_queue.clone());
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Add to Playlist...", move || {
                        store.open_playlist_picker(v_pl.clone());
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Quick Bookmark", move || {
                        store.quick_bookmark(v_book.clone());
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Open in New Tab", move || {
                        store.open_tab(
                            AppRoute::Watch(v_tab.id.clone()),
                            Some(v_tab.title.clone()),
                            false,
                        );
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Copy Clean URL", move || {
                        store.copy_share_url(&vid_copy, None);
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Toggle Watched", move || {
                        store.toggle_video_watched(&v_watched);
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Not Interested", move || {
                        store.dismiss_video(vid_dismiss.clone());
                        menu_open.set(false);
                    }))
                    .child(modern_menu_row("Hide Channel", move || {
                        store.hide_channel(cid_hide.clone());
                        menu_open.set(false);
                    }))
            },
        ))
}

fn modern_menu_row(label: &'static str, on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .items_start()
        .px_2()
        .py_1()
        .rounded_md()
        .hover(|s| s.bg(move || theme().accent))
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().popover_foreground),
        )
}

fn styled_filter_chip(
    store: AppStore,
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_reactive = label.into_reactive();
    button()
        .selected(selected)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1()
        .min_h(px(30.0))
        .px_3()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(move || {
            if store.ui_layout_style() == UiLayoutStyle::CinemaModern {
                AdaptiveColor::TRANSPARENT
            } else if selected() {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if store.ui_layout_style() == UiLayoutStyle::CinemaModern {
                if selected() {
                    theme().foreground
                } else {
                    theme().secondary
                }
            } else if selected() {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .hover(move |s| {
            s.bg(move || {
                if store.ui_layout_style() == UiLayoutStyle::CinemaModern {
                    if selected() {
                        theme().foreground.opacity(0.88)
                    } else {
                        theme().accent
                    }
                } else if selected() {
                    theme()
                        .color("primary-hover")
                        .unwrap_or_else(|| theme().primary)
                } else {
                    theme().accent
                }
            })
        })
        .child(
            text(move || label_reactive.get())
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if store.ui_layout_style() == UiLayoutStyle::CinemaModern {
                        if selected() {
                            theme().background
                        } else {
                            theme().secondary_foreground
                        }
                    } else if selected() {
                        theme().primary_foreground
                    } else {
                        theme().foreground
                    }
                }),
        )
}

fn feed_kind_pill(store: AppStore, label: &'static str, kind: FeedKind) -> impl IntoElement {
    styled_filter_chip(
        store,
        label,
        move || store.browse_feed_tab.get() == kind,
        move || store.browse_feed_tab.set(kind),
    )
}

fn feed_sort_pill(store: AppStore, label: &'static str, sort: FeedSort) -> impl IntoElement {
    styled_filter_chip(
        store,
        label,
        move || store.browse_sort.get() == sort,
        move || store.browse_sort.set(sort),
    )
}
