//! Uploader channel view: 160 px banner & 64 px circular avatar header, subscribe &
//! per-channel Overrides panel, all live channel tabs (`Videos`/`Shorts`/`Live`/`Playlists`/
//! `Posts`/`Releases`/`Podcasts`/`About`), and live remote in-channel search.

use ecclesia_tube_core::{
    ChannelId, CommunityPost, DistractionSettings, FeedKind, FilterSurface, PlaylistSummary,
    ShortsBehavior, VideoSummary,
};
use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::state::{AppRoute, AppStore, ChannelExtraTab};
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, UiVideoCardCallbacks, UiVideoCardExtras,
    format_compact_count, ui_badge, ui_button, ui_empty_state, ui_input, ui_pill_toggle,
    ui_separator, ui_surface, ui_switch, ui_video_card_rich,
};
use crate::ui::icons::{IconId, icon_svg};

/// Memoized subset of [`ecclesia_tube_core::AppSettings`] affecting the Channel view so unrelated
/// playback/filter/theme sliders never rebuild the channel video grid.
#[derive(Clone, PartialEq)]
struct ChannelViewPrefs {
    hide_unsubscribe_button: bool,
    confirm_before_unsubscribe: bool,
    shorts_behavior: ShortsBehavior,
    distraction: DistractionSettings,
}

/// Renders the uploader channel view for `store.active_channel`.
pub(crate) fn channel_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let overrides_open: Signal<bool> = signal(false);
    let confirm_unsub: Signal<bool> = signal(false);

    let channel_prefs = computed(move || {
        store.settings.with(|s| ChannelViewPrefs {
            hide_unsubscribe_button: s.parental.hide_unsubscribe_button,
            confirm_before_unsubscribe: s.subscriptions.confirm_before_unsubscribe,
            shorts_behavior: s.player.enhancements.shorts_behavior,
            distraction: s.distraction.clone(),
        })
    });

    scroll().flex_1().child(
        view()
            .p_5()
            .gap_4()
            // Top channel banner, avatar, identity, actions, and Overrides panel
            .child(dynamic(move || {
                let Some(details) = store.active_channel.get() else {
                    return ui_empty_state(
                        IconId::Channels,
                        "No channel selected",
                        "Select a channel from the sidebar or click any channel name on a video card.",
                        palette_fn,
                    )
                    .into_element();
                };

                let cid = details.summary.id.clone();
                let cname = details.summary.name.clone();
                let cid_toggle = cid.clone();
                let cname_toggle = cname.clone();
                let is_subscribed = store
                    .subscriptions
                    .with(|subs| subs.iter().any(|s| s.channel_id == cid));
                let prefs = channel_prefs.get();
                let hide_unsub = prefs.hide_unsubscribe_button && !store.parental_unlocked.get();
                let confirm_before_unsub = prefs.confirm_before_unsubscribe;
                let sub_count_text = (!prefs.distraction.hide_subscriber_counts)
                    .then_some(details.summary.subscriber_count)
                    .flatten()
                    .map(|c| format!("{} subscribers", format_compact_count(c)));

                let initial = cname
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_else(|| "C".to_owned());
                let banner_url = details.banner_url.clone();
                let avatar_url = details.summary.avatar_url.clone();
                let is_confirming_unsub = confirm_unsub.get();
                let is_ov_open = overrides_open.get();

                view()
                    .gap_4()
                    // Channel header card with 160 px banner + 64 px circular avatar
                    .child(
                        view()
                            .rounded_lg()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().card)
                            .overflow_hidden()
                            // 160 px full-width banner
                            .child(
                                view()
                                    .w_full()
                                    .h(px(160.0))
                                    .bg(move || theme().muted)
                                    .overflow_hidden()
                                    .relative()
                                    .items_center()
                                    .justify_center()
                                    .child(banner_url.map(|url| {
                                        image(url)
                                            .absolute()
                                            .inset_0()
                                            .w_full()
                                            .h_full()
                                            .object_fit(ResizeMode::Cover)
                                    })),
                            )
                            // Identity & Subscribe / Overrides row
                            .child(
                                view()
                                    .p_4()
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
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_3()
                                                    // 64 px circular avatar
                                                    .child(
                                                        view()
                                                            .w(px(64.0))
                                                            .h(px(64.0))
                                                            .rounded_full()
                                                            .border_2()
                                                            .border_color(move || theme().card)
                                                            .bg(move || theme().secondary)
                                                            .overflow_hidden()
                                                            .relative()
                                                            .items_center()
                                                            .justify_center()
                                                            .child(
                                                                text(initial)
                                                                    .text_xl()
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(move || {
                                                                        theme().secondary_foreground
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
                                                                        text(cname)
                                                                            .role(
                                                                                AccessibilityRole::Header,
                                                                            )
                                                                            .text_xl()
                                                                            .font_weight(
                                                                                FontWeight::SEMIBOLD,
                                                                            )
                                                                            .text_color(move || {
                                                                                theme()
                                                                                    .card_foreground
                                                                            }),
                                                                    )
                                                                    .child(
                                                                        details
                                                                            .summary
                                                                            .is_verified
                                                                            .then(|| {
                                                                                ui_badge(
                                                                                    "Verified",
                                                                                    BadgeTone::Primary,
                                                                                )
                                                                            }),
                                                                    ),
                                                            )
                                                            .child(
                                                                view()
                                                                    .flex_row()
                                                                    .flex_wrap()
                                                                    .items_center()
                                                                    .gap_2()
                                                                    .child(
                                                                        details.summary.handle.map(
                                                                            |h| {
                                                                                text(h)
                                                                                    .text_xs()
                                                                                    .text_color(
                                                                                        move || {
                                                                                            theme()
                                                                                                .muted_foreground
                                                                                        },
                                                                                    )
                                                                            },
                                                                        ),
                                                                    )
                                                                    .child(sub_count_text.map(
                                                                        |sc| {
                                                                            text(sc)
                                                                                .text_xs()
                                                                                .tabular_nums()
                                                                                .text_color(
                                                                                    move || {
                                                                                        theme()
                                                                                            .muted_foreground
                                                                                    },
                                                                                )
                                                                        },
                                                                    ))
                                                                    .child(details.country.map(
                                                                        |country| {
                                                                            ui_badge(
                                                                                country,
                                                                                BadgeTone::Neutral,
                                                                            )
                                                                        },
                                                                    )),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(ui_button(
                                                        if is_ov_open {
                                                            "Close Overrides"
                                                        } else {
                                                            "Channel Overrides"
                                                        },
                                                        if is_ov_open {
                                                            ButtonVariant::Secondary
                                                        } else {
                                                            ButtonVariant::Outline
                                                        },
                                                        ControlSize::Sm,
                                                        move || {
                                                            overrides_open.update(|v| *v = !*v);
                                                        },
                                                    ))
                                                    .child(if is_subscribed && hide_unsub {
                                                        ui_badge("Subscribed", BadgeTone::Success)
                                                            .into_element()
                                                    } else if is_subscribed && is_confirming_unsub {
                                                        let cid_ok = cid_toggle.clone();
                                                        let cname_ok = cname_toggle.clone();
                                                        view()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap_1()
                                                            .child(ui_button(
                                                                "Confirm Unsubscribe",
                                                                ButtonVariant::Danger,
                                                                ControlSize::Md,
                                                                move || {
                                                                    confirm_unsub.set(false);
                                                                    store.toggle_subscription(
                                                                        cid_ok.clone(),
                                                                        cname_ok.clone(),
                                                                    );
                                                                },
                                                            ))
                                                            .child(ui_button(
                                                                "Cancel",
                                                                ButtonVariant::Ghost,
                                                                ControlSize::Md,
                                                                move || confirm_unsub.set(false),
                                                            ))
                                                            .into_element()
                                                    } else {
                                                        ui_button(
                                                            if is_subscribed {
                                                                "Subscribed"
                                                            } else {
                                                                "Subscribe"
                                                            },
                                                            if is_subscribed {
                                                                ButtonVariant::Secondary
                                                            } else {
                                                                ButtonVariant::Primary
                                                            },
                                                            ControlSize::Md,
                                                            move || {
                                                                if is_subscribed
                                                                    && confirm_before_unsub
                                                                {
                                                                    confirm_unsub.set(true);
                                                                } else {
                                                                    store.toggle_subscription(
                                                                        cid_toggle.clone(),
                                                                        cname_toggle.clone(),
                                                                    );
                                                                }
                                                            },
                                                        )
                                                        .into_element()
                                                    }),
                                            ),
                                    )
                                    .child((!details.description.trim().is_empty()).then(|| {
                                        text(details.description)
                                            .selectable(true)
                                            .number_of_lines(3u32)
                                            .text_sm()
                                            .text_color(move || theme().muted_foreground)
                                    })),
                            ),
                    )
                    // Per-Channel Overrides panel
                    .child(is_ov_open.then(|| render_channel_overrides_panel(store, cid)))
                    .into_element()
            }))
            // Channel tabs + live remote in-channel search bar (kept outside content dynamic so
            // typing in the search box never loses focus!)
            .child(when(
                move || store.active_channel.with(Option::is_some),
                move || {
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
                                .gap_1()
                                .child(chan_extra_tab_pill(
                                    store,
                                    "Videos",
                                    ChannelExtraTab::Videos,
                                ))
                                .child(when(
                                    move || {
                                        let p = channel_prefs.get();
                                        !p.distraction.hide_shorts
                                            && !p.distraction.hide_channel_shorts_tab
                                            && !matches!(
                                                p.shorts_behavior,
                                                ShortsBehavior::HideCompletely
                                            )
                                    },
                                    move || {
                                        chan_extra_tab_pill(
                                            store,
                                            "Shorts",
                                            ChannelExtraTab::Shorts,
                                        )
                                    },
                                ))
                                .child(when(
                                    move || !channel_prefs.get().distraction.hide_live_streams,
                                    move || {
                                        chan_extra_tab_pill(store, "Live", ChannelExtraTab::Live)
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !channel_prefs
                                            .get()
                                            .distraction
                                            .hide_channel_playlists_tab
                                    },
                                    move || {
                                        chan_extra_tab_pill(
                                            store,
                                            "Playlists",
                                            ChannelExtraTab::Playlists,
                                        )
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !channel_prefs.get().distraction.hide_channel_posts_tab
                                    },
                                    move || {
                                        chan_extra_tab_pill(store, "Posts", ChannelExtraTab::Posts)
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !channel_prefs
                                            .get()
                                            .distraction
                                            .hide_channel_releases_tab
                                    },
                                    move || {
                                        chan_extra_tab_pill(
                                            store,
                                            "Releases",
                                            ChannelExtraTab::Releases,
                                        )
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !channel_prefs
                                            .get()
                                            .distraction
                                            .hide_channel_podcasts_tab
                                    },
                                    move || {
                                        chan_extra_tab_pill(
                                            store,
                                            "Podcasts",
                                            ChannelExtraTab::Podcasts,
                                        )
                                    },
                                ))
                                .child(chan_extra_tab_pill(
                                    store,
                                    "About",
                                    ChannelExtraTab::About,
                                )),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(
                                    ui_input(
                                        store.channel_search,
                                        "Search this channel (Enter)...".to_owned(),
                                        move |q| store.search_active_channel(q.to_owned()),
                                    )
                                    .w(px(230.0)),
                                )
                                .child(ui_button(
                                    "Search",
                                    ButtonVariant::Secondary,
                                    ControlSize::Sm,
                                    move || {
                                        let q = store.channel_search.get_untracked();
                                        store.search_active_channel(q);
                                    },
                                ))
                                .child(when(
                                    move || !store.channel_search.with(|q| q.trim().is_empty()),
                                    move || {
                                        ui_button(
                                            "Clear",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.search_active_channel(String::new()),
                                        )
                                    },
                                )),
                        )
                },
            ))
            // Active Channel Tab Body (or live In-Channel Search Results)
            .child(dynamic(move || {
                let Some(details) = store.active_channel.get() else {
                    return view().into_element();
                };
                let cid = details.summary.id.clone();
                let prefs = channel_prefs.get();
                let search_query = store.channel_search.get().trim().to_owned();

                if !search_query.is_empty() {
                    return render_channel_search_body(store, &cid, &search_query, &prefs);
                }

                let loading = store.channel_loading.get();
                match store.channel_extra_tab.get() {
                    ChannelExtraTab::Videos
                    | ChannelExtraTab::Shorts
                    | ChannelExtraTab::Live => {
                        let feed_kind = match store.channel_extra_tab.get() {
                            ChannelExtraTab::Shorts => FeedKind::Shorts,
                            ChannelExtraTab::Live => FeedKind::Live,
                            _ => FeedKind::Videos,
                        };
                        let source_items = {
                            let fetched = store.channel_feed_items.get();
                            if fetched.is_empty() {
                                store.feed_items.get()
                            } else {
                                fetched
                            }
                        };
                        let videos: Vec<VideoSummary> = source_items
                            .into_iter()
                            .filter(|item| {
                                item.video.channel_id == cid && item.feed_kind == feed_kind
                            })
                            .map(|item| item.video)
                            .filter(|v| store.should_show_video(v, FilterSurface::ChannelPage))
                            .collect();

                        if loading && videos.is_empty() {
                            return ui_empty_state(
                                IconId::Refresh,
                                "Loading channel uploads...",
                                "Fetching latest videos from this channel...",
                                palette_fn,
                            )
                            .into_element();
                        }
                        if videos.is_empty() {
                            return ui_empty_state(
                                IconId::Subscriptions,
                                "No videos in this channel tab",
                                "Switch tabs or refresh feeds to fetch the latest uploads.",
                                palette_fn,
                            )
                            .into_element();
                        }
                        render_video_grid(store, videos, &prefs.distraction).into_element()
                    }
                    ChannelExtraTab::Playlists => render_playlist_collection(
                        store,
                        store.channel_playlists.get(),
                        loading,
                        "No public playlists found",
                        "This channel has no public playlists or they have not finished loading.",
                    ),
                    ChannelExtraTab::Releases => render_playlist_collection(
                        store,
                        store.channel_releases.get(),
                        loading,
                        "No releases found",
                        "This channel does not publish album or single releases.",
                    ),
                    ChannelExtraTab::Podcasts => render_playlist_collection(
                        store,
                        store.channel_podcasts.get(),
                        loading,
                        "No podcasts found",
                        "This channel does not publish podcast collections.",
                    ),
                    ChannelExtraTab::Posts => {
                        let posts = store.channel_posts.get();
                        if loading && posts.is_empty() {
                            return ui_empty_state(
                                IconId::Refresh,
                                "Loading community posts...",
                                "Fetching community updates and polls...",
                                palette_fn,
                            )
                            .into_element();
                        }
                        if posts.is_empty() {
                            return ui_empty_state(
                                IconId::Chat,
                                "No community posts found",
                                "This channel has no recent community posts.",
                                palette_fn,
                            )
                            .into_element();
                        }
                        let mut col = view().gap_3();
                        for post in posts {
                            col = col.child(render_community_post_card(
                                store,
                                post,
                                &prefs.distraction,
                            ));
                        }
                        col.into_element()
                    }
                    ChannelExtraTab::About => {
                        let about_opt = store.channel_about.get();
                        if loading && about_opt.is_none() && details.description.is_empty() {
                            return ui_empty_state(
                                IconId::Refresh,
                                "Loading channel About details...",
                                "Fetching joined date, stats, and links...",
                                palette_fn,
                            )
                            .into_element();
                        }
                        let description = about_opt
                            .as_ref()
                            .map(|a| a.description.clone())
                            .filter(|d| !d.trim().is_empty())
                            .unwrap_or_else(|| details.description.clone());
                        let joined = about_opt.as_ref().and_then(|a| a.joined_date.clone());
                        let country = about_opt
                            .as_ref()
                            .and_then(|a| a.country.clone())
                            .or(details.country.clone());
                        let total_views = about_opt.as_ref().and_then(|a| a.total_views);
                        let video_count = about_opt.as_ref().and_then(|a| a.video_count);
                        let sub_count = about_opt
                            .as_ref()
                            .and_then(|a| a.subscriber_count)
                            .or(details.summary.subscriber_count);
                        let links = about_opt.map(|a| a.links).unwrap_or_default();

                        let mut about_card = ui_surface()
                            .gap_3()
                            .child(
                                text("About This Channel")
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().card_foreground),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(joined.map(|j| {
                                        ui_badge(format!("Joined: {j}"), BadgeTone::Neutral)
                                    }))
                                    .child(country.map(|c| {
                                        ui_badge(format!("Country: {c}"), BadgeTone::Neutral)
                                    }))
                                    .child(
                                        (!prefs.distraction.hide_view_counts)
                                            .then_some(total_views)
                                            .flatten()
                                            .map(|v| {
                                                ui_badge(
                                                    format!(
                                                        "{} total views",
                                                        format_compact_count(v)
                                                    ),
                                                    BadgeTone::Primary,
                                                )
                                            }),
                                    )
                                    .child(video_count.map(|vc| {
                                        ui_badge(
                                            format!("{} videos", format_compact_count(vc)),
                                            BadgeTone::Neutral,
                                        )
                                    }))
                                    .child(
                                        (!prefs.distraction.hide_subscriber_counts)
                                            .then_some(sub_count)
                                            .flatten()
                                            .map(|sc| {
                                                ui_badge(
                                                    format!(
                                                        "{} subscribers",
                                                        format_compact_count(sc)
                                                    ),
                                                    BadgeTone::Success,
                                                )
                                            }),
                                    ),
                            )
                            .child(ui_separator())
                            .child(
                                text(if description.trim().is_empty() {
                                    "No channel description published.".to_owned()
                                } else {
                                    description
                                })
                                .selectable(true)
                                .text_sm()
                                .text_color(move || theme().card_foreground),
                            );

                        if !prefs.distraction.hide_external_platform_links && !links.is_empty() {
                            let mut links_col = view().gap_2().child(ui_separator()).child(
                                text("External Links")
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().muted_foreground),
                            );
                            let mut links_row = view().flex_row().flex_wrap().gap_2();
                            for link in links {
                                let url = link.url.clone();
                                let label = if link.title.trim().is_empty() {
                                    link.url
                                } else {
                                    link.title
                                };
                                links_row = links_row.child(ui_button(
                                    SharedString::from(label),
                                    ButtonVariant::Outline,
                                    ControlSize::Sm,
                                    move || store.open_external_url(&url),
                                ));
                            }
                            links_col = links_col.child(links_row);
                            about_card = about_card.child(links_col);
                        }

                        about_card.into_element()
                    }
                }
            })),
    )
}

fn render_channel_overrides_panel(store: AppStore, cid: ChannelId) -> impl IntoElement {
    let ov_snapshot = store.channel_overrides.with(|map| {
        map.get(cid.as_str())
            .cloned()
            .unwrap_or_else(|| ecclesia_tube_core::ChannelFilterOverride::inherit_all(cid.clone()))
    });
    let cur_rate = ov_snapshot.playback_rate;
    let cur_shorts = ov_snapshot.hide_shorts;
    let cur_live = ov_snapshot.hide_live;
    let cur_sb = ov_snapshot.exclude_sponsorblock;
    let cur_bypass_title = ov_snapshot.bypass_title_filters;
    let cur_bypass_dur = ov_snapshot.bypass_duration_filters;

    let cid_rate = cid.clone();
    let cid_shorts = cid.clone();
    let cid_live = cid.clone();
    let cid_sb = cid.clone();
    let cid_title = cid.clone();
    let cid_dur = cid;

    let speed_choices: [(&str, Option<f32>); 7] = [
        ("Inherit", None),
        ("0.75x", Some(0.75)),
        ("1.0x", Some(1.0)),
        ("1.25x", Some(1.25)),
        ("1.5x", Some(1.5)),
        ("1.75x", Some(1.75)),
        ("2.0x", Some(2.0)),
    ];

    ui_surface()
        .gap_3()
        .child(
            text("Per-Channel Overrides")
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().card_foreground),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text("Default Playback Speed")
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                )
                .child(view().flex_row().flex_wrap().gap_1().children(
                    speed_choices.into_iter().map(move |(label, target)| {
                        let c_set = cid_rate.clone();
                        let matched = match (cur_rate, target) {
                            (None, None) => true,
                            (Some(a), Some(b)) => (a - b).abs() < 0.01,
                            _ => false,
                        };
                        ui_pill_toggle(
                            label,
                            move || {
                                if matched {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || {
                                let mut ov = store.get_channel_override(&c_set);
                                ov.playback_rate = target;
                                store.set_channel_override(ov);
                            },
                        )
                    }),
                )),
        )
        .child(ui_separator())
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text("Shorts Visibility Override")
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    view().flex_row().gap_1().children(
                        [
                            ("Inherit", None),
                            ("Show", Some(false)),
                            ("Hide", Some(true)),
                        ]
                        .into_iter()
                        .map(move |(label, target)| {
                            let c_set = cid_shorts.clone();
                            let matched = cur_shorts == target;
                            ui_pill_toggle(
                                label,
                                move || {
                                    if matched {
                                        PillState::Selected
                                    } else {
                                        PillState::Inactive
                                    }
                                },
                                move || {
                                    let mut ov = store.get_channel_override(&c_set);
                                    ov.hide_shorts = target;
                                    store.set_channel_override(ov);
                                },
                            )
                        }),
                    ),
                ),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text("Live Streams Visibility Override")
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    view().flex_row().gap_1().children(
                        [
                            ("Inherit", None),
                            ("Show", Some(false)),
                            ("Hide", Some(true)),
                        ]
                        .into_iter()
                        .map(move |(label, target)| {
                            let c_set = cid_live.clone();
                            let matched = cur_live == target;
                            ui_pill_toggle(
                                label,
                                move || {
                                    if matched {
                                        PillState::Selected
                                    } else {
                                        PillState::Inactive
                                    }
                                },
                                move || {
                                    let mut ov = store.get_channel_override(&c_set);
                                    ov.hide_live = target;
                                    store.set_channel_override(ov);
                                },
                            )
                        }),
                    ),
                ),
        )
        .child(ui_separator())
        .child(ui_switch(
            move || cur_sb,
            "Exclude this channel from SponsorBlock auto-skip",
            move |on| {
                let mut ov = store.get_channel_override(&cid_sb);
                ov.exclude_sponsorblock = on;
                store.set_channel_override(ov);
            },
        ))
        .child(ui_switch(
            move || cur_bypass_title,
            "Bypass global forbidden title keywords & regexes",
            move |on| {
                let mut ov = store.get_channel_override(&cid_title);
                ov.bypass_title_filters = on;
                store.set_channel_override(ov);
            },
        ))
        .child(ui_switch(
            move || cur_bypass_dur,
            "Bypass global min/max duration filters",
            move |on| {
                let mut ov = store.get_channel_override(&cid_dur);
                ov.bypass_duration_filters = on;
                store.set_channel_override(ov);
            },
        ))
}

fn render_channel_search_body(
    store: AppStore,
    cid: &ChannelId,
    query: &str,
    prefs: &ChannelViewPrefs,
) -> AnyElement {
    let palette_fn = move || store.current_palette();
    let searching = store.channel_search_loading.get();
    let remote = store.channel_search_results.get();

    if searching && remote.is_empty() {
        return ui_empty_state(
            IconId::Search,
            format!("Searching channel for \"{query}\"..."),
            "Running live in-channel search via pure-Rust extraction...",
            palette_fn,
        )
        .into_element();
    }

    let lower = query.to_ascii_lowercase();
    let videos: Vec<VideoSummary> = if !remote.is_empty() {
        remote
            .into_iter()
            .filter(|v| store.should_show_video(v, FilterSurface::ChannelPage))
            .collect()
    } else {
        let fallback_source = {
            let fetched = store.channel_feed_items.get();
            if fetched.is_empty() {
                store.feed_items.get()
            } else {
                fetched
            }
        };
        fallback_source
            .into_iter()
            .filter(|item| {
                item.video.channel_id == *cid
                    && item.video.title.to_ascii_lowercase().contains(&lower)
            })
            .map(|item| item.video)
            .filter(|v| store.should_show_video(v, FilterSurface::ChannelPage))
            .collect()
    };

    if videos.is_empty() {
        return ui_empty_state(
            IconId::Search,
            format!("No matching uploads for \"{query}\""),
            "Press Enter or click Search to query the channel's full remote catalog.",
            palette_fn,
        )
        .into_element();
    }

    view()
        .gap_3()
        .child(view().flex_row().items_center().gap_2().child(ui_badge(
            format!("{} channel matches for \"{query}\"", videos.len()),
            BadgeTone::Primary,
        )))
        .child(render_video_grid(store, videos, &prefs.distraction))
        .into_element()
}

fn render_playlist_collection(
    store: AppStore,
    items: Vec<PlaylistSummary>,
    loading: bool,
    empty_title: &'static str,
    empty_hint: &'static str,
) -> AnyElement {
    let palette_fn = move || store.current_palette();
    if loading && items.is_empty() {
        return ui_empty_state(
            IconId::Refresh,
            "Loading channel collection...",
            "Fetching playlists from this channel...",
            palette_fn,
        )
        .into_element();
    }
    if items.is_empty() {
        return ui_empty_state(IconId::Playlists, empty_title, empty_hint, palette_fn)
            .into_element();
    }

    let mut grid = view().flex_row().flex_wrap().gap_3();
    for pl in items {
        let pid = pl.id.clone();
        grid = grid.child(
            ui_surface()
                .w(px(300.0))
                .gap_2()
                .child(
                    text(pl.title)
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .number_of_lines(2u32)
                        .text_color(move || theme().card_foreground),
                )
                .child((!pl.description.trim().is_empty()).then(|| {
                    text(pl.description)
                        .text_xs()
                        .number_of_lines(2u32)
                        .text_color(move || theme().muted_foreground)
                }))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(ui_badge(
                            format!("{} videos", pl.item_count),
                            BadgeTone::Neutral,
                        ))
                        .child(ui_button(
                            "Open Playlist",
                            ButtonVariant::Primary,
                            ControlSize::Xs,
                            move || store.open_remote_playlist(pid.clone()),
                        )),
                ),
        );
    }
    grid.into_element()
}

fn render_community_post_card(
    store: AppStore,
    post: CommunityPost,
    distraction: &DistractionSettings,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let mut card = ui_surface()
        .gap_3()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(post.channel_name)
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text(post.published_label)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            text(post.text)
                .selectable(true)
                .text_sm()
                .text_color(move || theme().card_foreground),
        );

    if !post.image_urls.is_empty() && !distraction.blur_thumbnails {
        let mut img_row = view().flex_row().flex_wrap().gap_2();
        for url in post.image_urls.into_iter().take(4) {
            img_row = img_row.child(
                view()
                    .w(px(220.0))
                    .h(px(140.0))
                    .rounded_md()
                    .overflow_hidden()
                    .bg(move || theme().muted)
                    .child(image(url).w_full().h_full().object_fit(ResizeMode::Cover)),
            );
        }
        card = card.child(img_row);
    }

    if !post.poll_choices.is_empty() {
        let mut poll_col = view().gap_1().child(
            text("Poll options:")
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().muted_foreground),
        );
        for choice in post.poll_choices {
            poll_col = poll_col.child(
                view()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(move || theme().border)
                    .bg(move || theme().background)
                    .child(
                        text(choice)
                            .text_xs()
                            .text_color(move || theme().foreground),
                    ),
            );
        }
        card = card.child(poll_col);
    }

    if let Some(attached) = post.attached_video {
        let watch_v = attached.clone();
        card = card.child(
            button()
                .on_press(move || store.open_watch(watch_v.clone()))
                .flex_row()
                .items_center()
                .gap_3()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().background)
                .hover(|s| s.bg(move || theme().accent))
                .child(icon_svg(IconId::Play, palette_fn, "primary", 16.0))
                .child(
                    view()
                        .flex_1()
                        .gap_1()
                        .child(
                            text(attached.title)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text(attached.channel_name)
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                ),
        );
    }

    let mut footer = view().flex_row().items_center().gap_2();
    if !distraction.hide_like_counts
        && let Some(likes) = post.like_count
    {
        footer = footer.child(ui_badge(
            format!("{} likes", format_compact_count(likes)),
            BadgeTone::Neutral,
        ));
    }
    if let Some(comments) = post.comment_count {
        footer = footer.child(ui_badge(
            format!("{} comments", format_compact_count(comments)),
            BadgeTone::Neutral,
        ));
    }
    card.child(footer)
}

fn render_video_grid(
    store: AppStore,
    videos: Vec<VideoSummary>,
    distraction: &DistractionSettings,
) -> View {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let (da_titles_on, da_thumbs_on, hide_uploader) = store.settings.with_untracked(|s| {
        (
            s.enrichment.dearrow_titles_enabled,
            s.enrichment.dearrow_thumbnails_enabled,
            s.parental.hide_uploader_names && !store.parental_unlocked.get_untracked(),
        )
    });

    let mut grid = view().flex_row().flex_wrap().gap_4();
    for v in videos {
        let dearrow = store.dearrow_for_video(&v.id);
        let dearrow_title = dearrow
            .as_ref()
            .filter(|_| da_titles_on)
            .and_then(|d| d.title.as_deref());
        let dearrow_thumb = dearrow
            .as_ref()
            .filter(|_| da_thumbs_on)
            .and_then(|d| d.thumbnail_url.as_deref());
        let watched_ratio = store.video_watch_progress_ratio(&v.id).unwrap_or(0.0);
        let in_playlist = store.is_video_in_any_playlist(&v.id);

        let v_watch = v.clone();
        let v_tab = v.clone();
        let v_queue = v.clone();
        let v_book = v.clone();
        let v_next = v.clone();
        let v_pl = v.clone();
        let v_watched = v.clone();
        let vid_copy = v.id.clone();
        let vid_dismiss = v.id.clone();
        let vid_hover = v.id.clone();
        let c_id = v.channel_id.clone();
        let c_hide = v.channel_id.clone();
        let c_name = v.channel_name.clone();

        grid = grid.child(ui_video_card_rich(
            &v,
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
                on_open_channel: Box::new(move || {
                    store.open_channel(c_id.clone(), Some(c_name.clone()));
                }),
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
                on_play_next: Some(Box::new(move || store.play_next_insert(v_next.clone()))),
                on_add_to_playlist: Some(Box::new(move || {
                    store.open_playlist_picker(v_pl.clone());
                })),
                on_copy_url: Some(Box::new(move || store.copy_share_url(&vid_copy, None))),
                on_toggle_watched: Some(Box::new(move || store.toggle_video_watched(&v_watched))),
                on_dismiss: Some(Box::new(move || store.dismiss_video(vid_dismiss.clone()))),
                on_hide_channel: Some(Box::new(move || store.hide_channel(c_hide.clone()))),
            },
        ));
    }
    grid
}

fn chan_extra_tab_pill(
    store: AppStore,
    label: &'static str,
    tab: ChannelExtraTab,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.channel_extra_tab.get() == tab {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.select_channel_extra_tab(tab),
    )
}
