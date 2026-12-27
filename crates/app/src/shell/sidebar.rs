//! Resizable 3-click collapsible navigation rail (`Expanded (148..=360 px) -> Rail (54 px) ->
//! Hidden (0 px)`), hover tooltips in both List & Grid channel modes, real circular YouTube
//! channel avatars, configurable Channels Grid columns (`2..=5`), nested folder tree, and
//! privacy/parental status footer.

use std::collections::HashSet;

use ecclesia_tube_core::{ChannelId, LocalMediaKind, SidebarChannelsLayout, Subscription};
use nsh_base::{button, theme, tooltip};
use nsh_core::AccessibilityActionDef;
use nsh_core::prelude::*;

use crate::state::{
    AppRoute, AppStore, FolderTreeRow, LocalMediaFilter, SettingsCategory, SidebarMode,
};
use crate::ui::components::{BadgeTone, format_compact_count, ui_badge, ui_separator};
use crate::ui::i18n::is_rtl;
use crate::ui::icons::{IconId, icon_svg, ui_icon};
use crate::ui::motion::MOTION_FAST_MS;

/// Curated fallback avatar badge tones (deterministic per channel ID when offline or before
/// the remote YouTube channel avatar finishes loading).
const AVATAR_FALLBACK_HEX: [&str; 8] = [
    "#1d4ed8", "#0f766e", "#6d28d9", "#b45309", "#be123c", "#0369a1", "#15803d", "#4338ca",
];

/// Renders the resizable, 3-click collapsible desktop navigation sidebar.
pub(crate) fn sidebar(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let sidebar_icon_px = move || (store.current_icon_size_px() * 0.92).clamp(16.0, 32.0);
    let is_local = computed(move || store.is_local_workspace());

    let is_rail = move || {
        matches!(store.sidebar_mode.get(), SidebarMode::Rail)
            || store.settings.with(|s| s.appearance.hide_sidebar_labels)
    };

    let rail_panel = view()
        .h_full()
        .style_with(move |s| {
            let width = if store.settings.with(|st| st.appearance.hide_sidebar_labels) {
                54.0
            } else {
                match store.sidebar_mode.get() {
                    SidebarMode::Expanded => store.sidebar_width_px.get(),
                    SidebarMode::Rail => 54.0,
                    SidebarMode::Hidden => 0.0,
                }
            };
            s.w(px(width))
        })
        .bg(move || theme().sidebar)
        .transition_colors()
        .duration(MOTION_FAST_MS)
        // Compact brand header (left-sidebar collapse toggle lives at far-left of the Omnibar)
        .child(when(
            move || !is_rail() && !store.settings.with(|s| s.appearance.hide_header_logo),
            move || {
                view().flex_row().items_center().px_3().pt_2().pb_1().child(
                    text(move || store.tr("app.name"))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .number_of_lines(1u32)
                        .text_color(move || theme().sidebar_foreground),
                )
            },
        ))
        // Scrollable adaptive destinations (Online channels vs dedicated Local Media workspace)
        .child(scroll().flex_1().child(dynamic(move || {
            if is_local.get() {
                render_local_sidebar_body(store).into_element()
            } else {
                render_online_sidebar_body(store).into_element()
            }
        })))
        // Bottom Privacy / Proxy, Workspace Quick-Switch & Settings footer
        .child(
            view()
                .px(px(6.0))
                .py_2()
                .gap_1()
                .border_t_1()
                .border_color(move || theme().sidebar_border)
                .child(when(
                    move || !is_rail(),
                    move || {
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .px_1()
                            .child(
                                button()
                                    .on_press(move || {
                                        store.open_settings(SettingsCategory::Proxy);
                                    })
                                    .child(dynamic(move || {
                                        let enabled = store.settings.with(|s| s.proxy.enabled);
                                        if enabled {
                                            ui_badge("Proxy / Tor", BadgeTone::Success)
                                        } else {
                                            ui_badge("Direct Local", BadgeTone::Neutral)
                                        }
                                    })),
                            )
                            .child(
                                button()
                                    .on_press(move || {
                                        store.open_settings(SettingsCategory::Parental);
                                    })
                                    .child(dynamic(move || {
                                        let has_lock = store.parental_has_passphrase.get()
                                            || store
                                                .settings
                                                .with(|s| s.parental.passphrase_hash.is_some());
                                        let unlocked = store.parental_unlocked.get();
                                        if has_lock && !unlocked {
                                            ui_badge("Locked", BadgeTone::Warning)
                                        } else {
                                            ui_badge("Private", BadgeTone::Neutral)
                                        }
                                    })),
                            )
                    },
                ))
                .child(dynamic(move || {
                    if is_local.get() {
                        button()
                            .accessibility_label("Switch to Online")
                            .tooltip(
                                tooltip()
                                    .disabled(move || !is_rail())
                                    .placement(Placement::Right)
                                    .offset(Points(8.0))
                                    .delay(120.0)
                                    .px_2()
                                    .py_1()
                                    .rounded(move || theme().radius)
                                    .border_1()
                                    .border_color(move || theme().border)
                                    .bg(move || theme().popover)
                                    .shadow_md()
                                    .child(
                                        text("Switch to Online")
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || theme().popover_foreground),
                                    ),
                            )
                            .on_press(move || store.switch_to_online_workspace())
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .style_with(move |s| if is_rail() { s.px_1() } else { s.px_3() })
                            .gap_2()
                            .w_full()
                            .h(px(32.0))
                            .rounded_full()
                            .border_1()
                            .border_color(move || theme().primary)
                            .bg(move || theme().primary.opacity(0.14))
                            .hover(|s| s.bg(move || theme().primary.opacity(0.24)))
                            .focus_visible(|s| {
                                s.outline(px(2.0)).outline_color(move || theme().ring)
                            })
                            .child(ui_icon(
                                IconId::Globe,
                                palette_fn,
                                icon_mode_fn,
                                "primary",
                                sidebar_icon_px,
                            ))
                            .child(when(
                                move || !is_rail(),
                                || {
                                    text("Switch to Online")
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .number_of_lines(1u32)
                                        .text_color(move || theme().sidebar_foreground)
                                },
                            ))
                            .into_element()
                    } else {
                        button()
                            .accessibility_label("Local Media")
                            .tooltip(
                                tooltip()
                                    .disabled(move || !is_rail())
                                    .placement(Placement::Right)
                                    .offset(Points(8.0))
                                    .delay(120.0)
                                    .px_2()
                                    .py_1()
                                    .rounded(move || theme().radius)
                                    .border_1()
                                    .border_color(move || theme().border)
                                    .bg(move || theme().popover)
                                    .shadow_md()
                                    .child(
                                        text("Local Media")
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || theme().popover_foreground),
                                    ),
                            )
                            .on_press(move || store.switch_to_local_workspace())
                            .flex_row()
                            .items_center()
                            .style_with(move |s| {
                                if is_rail() {
                                    s.justify_center().px_1()
                                } else {
                                    s.px_2()
                                }
                            })
                            .gap_2()
                            .w_full()
                            .h(px(32.0))
                            .rounded(move || theme().radius)
                            .bg(move || theme().secondary)
                            .border_1()
                            .border_color(move || theme().sidebar_border)
                            .hover(|s| s.bg(move || theme().sidebar_accent))
                            .focus_visible(|s| {
                                s.outline(px(2.0)).outline_color(move || theme().ring)
                            })
                            .child(ui_icon(
                                IconId::HardDrive,
                                palette_fn,
                                icon_mode_fn,
                                "sidebar-foreground",
                                sidebar_icon_px,
                            ))
                            .child(when(
                                move || !is_rail(),
                                || {
                                    text("Local Media")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .number_of_lines(1u32)
                                        .text_color(move || theme().sidebar_foreground)
                                },
                            ))
                            .into_element()
                    }
                }))
                .child(
                    button()
                        .accessibility_label(move || Some(store.tr("nav.settings")))
                        .tooltip(
                            tooltip()
                                .disabled(move || !is_rail())
                                .placement(Placement::Right)
                                .offset(Points(8.0))
                                .delay(120.0)
                                .px_2()
                                .py_1()
                                .rounded(move || theme().radius)
                                .border_1()
                                .border_color(move || theme().border)
                                .bg(move || theme().popover)
                                .shadow_md()
                                .child(
                                    text(move || store.tr("nav.settings"))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().popover_foreground),
                                ),
                        )
                        .on_press(move || store.open_settings(SettingsCategory::Appearance))
                        .flex_row()
                        .items_center()
                        .style_with(move |s| {
                            if is_rail() {
                                s.justify_center().px_1()
                            } else {
                                s.px_2()
                            }
                        })
                        .gap_2()
                        .w_full()
                        .h(px(38.0))
                        .rounded(move || theme().radius)
                        .hover(|s| s.bg(move || theme().sidebar_accent))
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                        .child(ui_icon(
                            IconId::Settings,
                            palette_fn,
                            icon_mode_fn,
                            "sidebar-foreground",
                            sidebar_icon_px,
                        ))
                        .child(when(
                            move || !is_rail(),
                            move || {
                                text(move || store.tr("nav.settings"))
                                    .text_sm()
                                    .text_color(move || theme().sidebar_foreground)
                            },
                        )),
                ),
        );

    view()
        .h_full()
        .flex_row()
        .flex_shrink_0()
        .child(rail_panel)
        .child(render_sidebar_splitter(store))
}

/// Renders the tailored Local Media Workspace navigation rail with media-type filters,
/// file/folder picker quick actions, Queue, Playlists, History, Year in Review, and Offline.
fn render_local_sidebar_body(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let is_rail = move || {
        matches!(store.sidebar_mode.get(), SidebarMode::Rail)
            || store.settings.with(|s| s.appearance.hide_sidebar_labels)
    };

    view()
        .px(px(6.0))
        .py_2()
        .gap_1()
        .child(local_nav_item(
            store,
            IconId::HardDrive,
            "All Local Media",
            LocalMediaFilter::All,
            Some(Box::new(move || store.local_media_items.with(Vec::len))),
        ))
        .child(local_nav_item(
            store,
            IconId::Play,
            "Local Videos",
            LocalMediaFilter::Video,
            Some(Box::new(move || {
                store.local_media_items.with(|items| {
                    items
                        .iter()
                        .filter(|i| i.media_kind == LocalMediaKind::Video)
                        .count()
                })
            })),
        ))
        .child(local_nav_item(
            store,
            IconId::MusicNote,
            "Music",
            LocalMediaFilter::Music,
            Some(Box::new(move || {
                store.local_media_items.with(|items| {
                    items
                        .iter()
                        .filter(|i| i.media_kind == LocalMediaKind::Music)
                        .count()
                })
            })),
        ))
        .child(local_nav_item(
            store,
            IconId::AudioOnly,
            "Audio & Podcasts",
            LocalMediaFilter::Audio,
            Some(Box::new(move || {
                store.local_media_items.with(|items| {
                    items
                        .iter()
                        .filter(|i| i.media_kind == LocalMediaKind::Audio)
                        .count()
                })
            })),
        ))
        .child(local_nav_item(
            store,
            IconId::Star,
            "Favorites",
            LocalMediaFilter::Favorites,
            Some(Box::new(move || {
                store
                    .local_media_items
                    .with(|items| items.iter().filter(|i| i.is_favorite).count())
            })),
        ))
        .child(local_nav_item(
            store,
            IconId::FolderOpen,
            "Folders",
            LocalMediaFilter::Folders,
            Some(Box::new(move || store.local_media_folders.with(Vec::len))),
        ))
        .child(when(
            move || !is_rail(),
            move || {
                view()
                    .px_1()
                    .pt_1()
                    .pb_1()
                    .gap_1()
                    .child(
                        button()
                            .accessibility_label("Open local video, music, or audio files")
                            .on_press(move || store.open_local_media_files_picker())
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .w_full()
                            .h(px(30.0))
                            .px_2()
                            .rounded(move || theme().radius)
                            .bg(move || theme().primary)
                            .hover(|s| {
                                s.bg(move || {
                                    theme()
                                        .color("primary-hover")
                                        .unwrap_or_else(|| theme().primary.opacity(0.9))
                                })
                            })
                            .focus_visible(|s| {
                                s.outline(px(2.0)).outline_color(move || theme().ring)
                            })
                            .child(icon_svg(
                                IconId::Plus,
                                palette_fn,
                                "primary-foreground",
                                14.0,
                            ))
                            .child(
                                text("Open Files...")
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .number_of_lines(1u32)
                                    .text_color(move || theme().primary_foreground),
                            ),
                    )
                    .child(
                        button()
                            .accessibility_label("Add local media folder")
                            .on_press(move || store.add_local_media_folder_picker())
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .w_full()
                            .h(px(30.0))
                            .px_2()
                            .rounded(move || theme().radius)
                            .bg(move || theme().secondary)
                            .border_1()
                            .border_color(move || theme().sidebar_border)
                            .hover(|s| s.bg(move || theme().sidebar_accent))
                            .focus_visible(|s| {
                                s.outline(px(2.0)).outline_color(move || theme().ring)
                            })
                            .child(ui_icon(
                                IconId::FolderOpen,
                                palette_fn,
                                icon_mode_fn,
                                "sidebar-foreground",
                                || 14.0,
                            ))
                            .child(
                                text("Add Folder...")
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .number_of_lines(1u32)
                                    .text_color(move || theme().sidebar_foreground),
                            ),
                    )
            },
        ))
        .child(ui_separator())
        .child(nav_item(
            store,
            IconId::Queue,
            move || store.tr("nav.queue"),
            AppRoute::Queue,
            Some(Box::new(move || store.watch_queue.with(Vec::len))),
        ))
        .child(when(
            move || {
                !store
                    .settings
                    .with(|s| s.distraction.hide_playlists_in_sidebar)
            },
            move || {
                nav_item(
                    store,
                    IconId::Playlists,
                    move || store.tr("nav.playlists"),
                    AppRoute::Playlists,
                    Some(Box::new(move || store.playlists.with(Vec::len))),
                )
            },
        ))
        .child(nav_item(
            store,
            IconId::History,
            move || store.tr("nav.history"),
            AppRoute::History,
            None,
        ))
        .child(recap_nav_item(store))
        .child(nav_item(
            store,
            IconId::Offline,
            move || store.tr("nav.offline"),
            AppRoute::Offline,
            None,
        ))
}

/// Renders the Online workspace navigation rail with primary destinations, Year in Review,
/// nested folders, and the real-avatar List/Grid subscribed channels section.
fn render_online_sidebar_body(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let sub_icon_px = move || (store.current_icon_size_px() * 0.792).clamp(15.0, 28.0);
    let is_rail = move || {
        matches!(store.sidebar_mode.get(), SidebarMode::Rail)
            || store.settings.with(|s| s.appearance.hide_sidebar_labels)
    };

    view()
        .px(px(6.0))
        .py_2()
        .gap_1()
        .child(nav_item(
            store,
            IconId::Subscriptions,
            move || store.tr("nav.subscriptions"),
            AppRoute::Subscriptions,
            None,
        ))
        .child(nav_item(
            store,
            IconId::Channels,
            move || store.tr("nav.channels"),
            AppRoute::Channels,
            None,
        ))
        .child(when(
            move || {
                store.settings.with(|s| {
                    !s.distraction.hide_discovery && !s.distraction.hide_popular_in_sidebar
                })
            },
            move || {
                nav_item(
                    store,
                    IconId::Explore,
                    move || store.tr("nav.explore"),
                    AppRoute::Explore,
                    None,
                )
            },
        ))
        .child(ui_separator())
        .child(nav_item(
            store,
            IconId::Queue,
            move || store.tr("nav.queue"),
            AppRoute::Queue,
            Some(Box::new(move || store.watch_queue.with(Vec::len))),
        ))
        .child(when(
            move || {
                !store
                    .settings
                    .with(|s| s.distraction.hide_playlists_in_sidebar)
            },
            move || {
                nav_item(
                    store,
                    IconId::Playlists,
                    move || store.tr("nav.playlists"),
                    AppRoute::Playlists,
                    Some(Box::new(move || store.playlists.with(Vec::len))),
                )
            },
        ))
        .child(nav_item(
            store,
            IconId::History,
            move || store.tr("nav.history"),
            AppRoute::History,
            None,
        ))
        .child(recap_nav_item(store))
        .child(nav_item(
            store,
            IconId::Downloads,
            move || store.tr("nav.downloads"),
            AppRoute::Downloads,
            Some(Box::new(move || store.downloads.with(Vec::len))),
        ))
        .child(nav_item(
            store,
            IconId::Offline,
            move || store.tr("nav.offline"),
            AppRoute::Offline,
            None,
        ))
        // Folders and Subscribed Channels (Expanded mode)
        .child(when(
            move || !is_rail(),
            move || {
                view()
                    .mt_2()
                    .gap_1()
                    .child(ui_separator())
                    .child(
                        text(move || store.tr("folders.title"))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().muted_foreground)
                            .px_2()
                            .py_1(),
                    )
                    .child(each(
                        move || store.folder_tree_rows(),
                        |row: &FolderTreeRow| row.folder.id.as_str().to_owned(),
                        move |row_sig, _| {
                            let fid = row_sig.with_untracked(|r| r.folder.id.clone());
                            let is_sel =
                                move || store.selected_folder_id.get().as_ref() == Some(&fid);
                            let indent_px =
                                row_sig.with_untracked(|r| (r.depth.min(4) as f32) * 12.0);
                            button()
                                .tooltip(
                                    tooltip()
                                        .placement(Placement::Right)
                                        .offset(Points(8.0))
                                        .delay(200.0)
                                        .px_2()
                                        .py_1()
                                        .rounded(move || theme().radius)
                                        .border_1()
                                        .border_color(move || theme().border)
                                        .bg(move || theme().popover)
                                        .shadow_md()
                                        .child(
                                            text(move || {
                                                SharedString::from(row_sig.get().folder.name)
                                            })
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || theme().popover_foreground),
                                        ),
                                )
                                .on_press(move || {
                                    let next_id = row_sig.with_untracked(|r| r.folder.id.clone());
                                    let cur = store.selected_folder_id.get_untracked();
                                    if cur.as_ref() == Some(&next_id) {
                                        store.selected_folder_id.set(None);
                                    } else {
                                        store.selected_folder_id.set(Some(next_id));
                                    }
                                    store.navigate(AppRoute::Subscriptions);
                                })
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .pr_2()
                                .style_with(move |s| s.pl(px(8.0 + indent_px)))
                                .py_1()
                                .rounded(move || theme().radius)
                                .bg(move || {
                                    if is_sel() {
                                        theme().sidebar_accent
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .hover(|s| s.bg(move || theme().sidebar_accent))
                                .child(ui_icon(
                                    IconId::Folder,
                                    palette_fn,
                                    icon_mode_fn,
                                    "sidebar-foreground",
                                    sub_icon_px,
                                ))
                                .child(
                                    text(move || SharedString::from(row_sig.get().folder.name))
                                        .text_xs()
                                        .number_of_lines(1u32)
                                        .text_color(move || theme().sidebar_foreground),
                                )
                        },
                    ))
                    .child(when(
                        move || {
                            !store
                                .settings
                                .with(|s| s.distraction.hide_active_subscriptions_in_sidebar)
                        },
                        move || render_sidebar_channels_section(store),
                    ))
            },
        ))
}

/// Renders the redesigned Subscribed Channels block with an inline List/Grid toggle, real circular
/// YouTube channel avatars, hover tooltips in both List & Grid modes, and dynamically sized Grid
/// icons honoring `sidebar_channels_grid_columns` (`2..=5`) and live sidebar width.
fn render_sidebar_channels_section(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();

    view()
        .gap_1()
        .pt_1()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_1()
                .px_2()
                .pt_1()
                .pb_1()
                .child(
                    text(move || {
                        let count = store.subscriptions.with(Vec::len);
                        let label = store.tr("nav.channels");
                        if count > 0 {
                            SharedString::from(format!("{label} ({count})"))
                        } else {
                            label
                        }
                    })
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .number_of_lines(1u32)
                    .text_color(move || theme().muted_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .p(px(2.0))
                        .rounded_md()
                        .border_1()
                        .border_color(move || theme().sidebar_border)
                        .bg(move || theme().card)
                        .child(sidebar_mode_micro_btn(
                            store,
                            IconId::ListView,
                            "List view (avatars + names)",
                            SidebarChannelsLayout::List,
                            palette_fn,
                        ))
                        .child(sidebar_mode_micro_btn(
                            store,
                            IconId::Grid,
                            "Grid view (larger channel icons)",
                            SidebarChannelsLayout::Grid,
                            palette_fn,
                        )),
                ),
        )
        .child(dynamic(move || {
            let subs = store.subscriptions.get();
            let layout = store
                .settings
                .with(|s| s.appearance.sidebar_channels_layout);
            let blur_thumbs = store.settings.with(|s| s.distraction.blur_thumbnails);
            let hide_subs = store
                .settings
                .with(|s| s.distraction.hide_subscriber_counts);
            let active_route = store.current_route();
            let live_channels: HashSet<ChannelId> = store.feed_items.with(|items| {
                items
                    .iter()
                    .filter(|item| item.video.is_live)
                    .map(|item| item.video.channel_id.clone())
                    .collect()
            });

            if subs.is_empty() {
                return view().into_element();
            }

            match layout {
                SidebarChannelsLayout::List => {
                    let mut col = view().gap(px(2.0));
                    for sub in subs {
                        let is_active = matches!(
                            &active_route,
                            AppRoute::Channel(cid) if cid == &sub.channel_id
                        );
                        let is_live = live_channels.contains(&sub.channel_id);
                        let name = SharedString::from(sub.channel_name.clone());
                        let cid_click = sub.channel_id.clone();
                        let cname_click = sub.channel_name.clone();
                        col = col.child(
                            button()
                                .accessibility_label(name.clone())
                                .tooltip(render_channel_tooltip(
                                    name.clone(),
                                    sub.subscriber_count,
                                    is_live,
                                    hide_subs,
                                ))
                                .on_press(move || {
                                    store
                                        .open_channel(cid_click.clone(), Some(cname_click.clone()));
                                })
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .px_2()
                                .py_1()
                                .rounded(move || theme().radius)
                                .bg(move || {
                                    if is_active {
                                        theme().sidebar_accent
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .hover(|s| s.bg(move || theme().sidebar_accent))
                                .child(render_channel_avatar(&sub, 27.0, is_active, blur_thumbs))
                                .child(
                                    text(name)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_xs()
                                        .font_weight(if is_active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .number_of_lines(1u32)
                                        .text_color(move || theme().sidebar_foreground),
                                )
                                .child(if is_live {
                                    Some(
                                        view()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(move || theme().destructive),
                                    )
                                } else {
                                    None
                                }),
                        );
                    }
                    col.into_element()
                }
                SidebarChannelsLayout::Grid => {
                    let cols = usize::from(store.sidebar_channels_grid_columns()).clamp(2, 5);
                    let sidebar_w = store.sidebar_width_px.get();
                    let gap_px = 6.0_f32;
                    let inner_w = (sidebar_w - 20.0).max(120.0);
                    let cell_px = ((inner_w - gap_px * (cols.saturating_sub(1) as f32))
                        / (cols as f32))
                        .floor()
                        .clamp(32.0, 74.0);

                    let mut rows_col = view().px(px(4.0)).pt_1().gap(px(gap_px));
                    for chunk in subs.chunks(cols) {
                        let mut row = view().flex_row().items_center().gap(px(gap_px));
                        for sub in chunk {
                            let is_active = matches!(
                                &active_route,
                                AppRoute::Channel(cid) if cid == &sub.channel_id
                            );
                            let is_live = live_channels.contains(&sub.channel_id);
                            let name = SharedString::from(sub.channel_name.clone());
                            let cid_click = sub.channel_id.clone();
                            let cname_click = sub.channel_name.clone();
                            let hovered = signal(false);

                            row = row.child(
                                button()
                                    .accessibility_label(name.clone())
                                    .tooltip(render_channel_tooltip(
                                        name,
                                        sub.subscriber_count,
                                        is_live,
                                        hide_subs,
                                    ))
                                    .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
                                    .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
                                    .on_press(move || {
                                        store.open_channel(
                                            cid_click.clone(),
                                            Some(cname_click.clone()),
                                        );
                                    })
                                    .relative()
                                    .w(px(cell_px))
                                    .h(px(cell_px))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .p(px(2.0))
                                    .border_2()
                                    .border_color(move || {
                                        if is_active || hovered.get() {
                                            theme().primary
                                        } else {
                                            AdaptiveColor::TRANSPARENT
                                        }
                                    })
                                    .bg(move || {
                                        if is_active {
                                            theme().sidebar_accent
                                        } else {
                                            AdaptiveColor::TRANSPARENT
                                        }
                                    })
                                    .hover(|s| s.bg(move || theme().sidebar_accent))
                                    .child(render_channel_avatar(
                                        sub,
                                        (cell_px - 6.0).max(27.0),
                                        is_active,
                                        blur_thumbs,
                                    ))
                                    .child(if is_live {
                                        Some(
                                            view()
                                                .absolute()
                                                .bottom(px(0.0))
                                                .right(px(0.0))
                                                .w(px(10.0))
                                                .h(px(10.0))
                                                .rounded_full()
                                                .bg(move || theme().destructive)
                                                .border_2()
                                                .border_color(move || theme().sidebar),
                                        )
                                    } else {
                                        None
                                    }),
                            );
                        }
                        rows_col = rows_col.child(row);
                    }
                    rows_col.into_element()
                }
            }
        }))
}

/// Renders the prototype-matched floating hover card for a subscribed channel in both List and
/// Grid sidebar modes, showing the channel name, live dot (when streaming), and formatted
/// subscriber count (when publicly disclosed and not hidden by Distraction-Free settings).
fn render_channel_tooltip(
    name: SharedString,
    subscriber_count: Option<u64>,
    is_live: bool,
    hide_subscriber_counts: bool,
) -> nsh_base::TooltipElement {
    let subs_label = (!hide_subscriber_counts)
        .then_some(subscriber_count)
        .flatten()
        .map(|count| format!("{} subscribers", format_compact_count(count)));
    let meta_line = match (is_live, subs_label) {
        (true, Some(subs)) => Some(SharedString::from(format!("Live now | {subs}"))),
        (true, None) => Some(SharedString::from("Live now")),
        (false, Some(subs)) => Some(SharedString::from(subs)),
        (false, None) => None,
    };

    tooltip()
        .placement(Placement::Right)
        .offset(Points(10.0))
        .delay(120.0)
        .px(px(10.0))
        .py(px(6.0))
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .shadow_md()
        .child(
            view()
                .gap(px(2.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(if is_live {
                            Some(
                                view()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(move || theme().destructive),
                            )
                        } else {
                            None
                        })
                        .child(
                            text(name)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().popover_foreground),
                        ),
                )
                .child(meta_line.map(|line| {
                    text(line)
                        .text_xs()
                        .text_color(move || theme().muted_foreground)
                })),
        )
}

fn sidebar_mode_micro_btn(
    store: AppStore,
    icon: IconId,
    tip: &'static str,
    target: SidebarChannelsLayout,
    palette_fn: impl Fn() -> crate::ui::theme::ThemePalette + Copy + 'static,
) -> impl IntoElement {
    let active = move || {
        store
            .settings
            .with(|s| s.appearance.sidebar_channels_layout == target)
    };
    button()
        .accessibility_label(tip)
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
                    text(tip)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().popover_foreground),
                ),
        )
        .on_press(move || store.set_sidebar_channels_layout(target))
        .w(px(22.0))
        .h(px(20.0))
        .rounded_sm()
        .items_center()
        .justify_center()
        .bg(move || {
            if active() {
                theme().primary
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .hover(move |s| {
            s.bg(move || {
                if active() {
                    theme().primary
                } else {
                    theme().sidebar_accent
                }
            })
        })
        .child(dynamic(move || {
            let token = if active() {
                "primary-foreground"
            } else {
                "muted-foreground"
            };
            icon_svg(icon, palette_fn, token, 13.0)
        }))
}

/// Renders a circular channel avatar using the channel's real YouTube icon URL when available,
/// with a crisp deterministic color monogram underneath while loading or offline.
fn render_channel_avatar(
    sub: &Subscription,
    diameter_px: f32,
    is_active: bool,
    blur_thumbs: bool,
) -> impl IntoElement {
    let monogram = channel_monogram(&sub.channel_name);
    let fallback_hex = fallback_avatar_hex(sub.channel_id.as_str());
    let fallback_bg = crate::ui::theme::adaptive_color_from_hex(fallback_hex, 1.0);
    let avatar_url = sub
        .avatar_url
        .clone()
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty());
    let font_pt = (diameter_px * 0.36).clamp(10.0, 20.0);

    view()
        .w(px(diameter_px))
        .h(px(diameter_px))
        .flex_shrink_0()
        .rounded_full()
        .overflow_hidden()
        .relative()
        .border_1()
        .border_color(move || {
            if is_active {
                theme().primary
            } else {
                theme().sidebar_border
            }
        })
        .bg(move || fallback_bg)
        .items_center()
        .justify_center()
        .child(
            text(monogram)
                .text_size(px(font_pt))
                .font_weight(FontWeight::BOLD)
                .text_color(move || theme().primary_foreground),
        )
        .child(match (avatar_url, blur_thumbs) {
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
}

fn channel_monogram(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().filter(|w| !w.is_empty()).collect();
    if words.len() >= 2 {
        let mut out = String::new();
        if let Some(c1) = words[0].chars().find(|c| c.is_alphanumeric()) {
            out.extend(c1.to_uppercase());
        }
        if let Some(c2) = words[1].chars().find(|c| c.is_alphanumeric()) {
            out.extend(c2.to_uppercase());
        }
        if !out.is_empty() {
            return out;
        }
    }
    let chars: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if chars.is_empty() {
        "CH".to_owned()
    } else {
        chars
    }
}

fn fallback_avatar_hex(channel_id: &str) -> &'static str {
    let hash = channel_id.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(usize::from(b))
    });
    AVATAR_FALLBACK_HEX[hash % AVATAR_FALLBACK_HEX.len()]
}

/// Sleek `6 px` vertical drag splitter on the trailing edge of the left navigation sidebar.
/// Dragging right expands up to `360 px`; dragging left shrinks down to `148 px` (or `< 96 px`
/// to snap into compact `54 px` Rail mode); double-clicking resets cleanly to `192 px`.
fn render_sidebar_splitter(store: AppStore) -> impl IntoElement {
    let drag_start_w = stored(192.0_f32);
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
        .label("Resize Left Sidebar")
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
            let cur = store.sidebar_width_px.get_untracked();
            match action {
                "increment" => {
                    store.set_sidebar_width_live(cur + 16.0);
                    store.commit_sidebar_width();
                }
                "decrement" => {
                    store.set_sidebar_width_live(cur - 16.0);
                    store.commit_sidebar_width();
                }
                _ => {}
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .claim_touches(TouchClaim::on_start().ask(|req: &ClaimRequest| req.claim()))
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
            let cur_w = match store.sidebar_mode.get_untracked() {
                SidebarMode::Rail => 54.0,
                _ => store.sidebar_width_px.get_untracked(),
            };
            drag_start_w.replace(cur_w);
            drag_start_page_x.replace(e.page.x.0);
            let prev_ts = last_tap_ms.get();
            last_tap_ms.replace(e.timestamp);
            if prev_ts > 0.0 && (e.timestamp - prev_ts) < 350.0 {
                did_double_click.replace(true);
                dragging.set(false);
                store.reset_sidebar_width();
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
                drag_start_w.get() - dx
            } else {
                drag_start_w.get() + dx
            };
            store.set_sidebar_width_live(next_w);
        })
        .on_responder_release(move |_: &ResponderEvent| {
            dragging.set(false);
            if !did_double_click.get() {
                store.commit_sidebar_width();
            }
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            dragging.set(false);
            if !did_double_click.get() {
                store.commit_sidebar_width();
            }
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
                    if dragging.get() || hovered.get() {
                        theme().primary
                    } else {
                        theme().sidebar_border
                    }
                }),
        )
}

fn sidebar_nav_button(
    store: AppStore,
    icon: IconId,
    label: impl Fn() -> SharedString + Copy + 'static,
    is_active: impl Fn() -> bool + 'static,
    count: Option<Box<dyn Fn() -> usize>>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let sidebar_icon_px = move || (store.current_icon_size_px() * 0.92).clamp(16.0, 32.0);
    let is_rail = move || {
        matches!(store.sidebar_mode.get(), SidebarMode::Rail)
            || store.settings.with(|s| s.appearance.hide_sidebar_labels)
    };

    button()
        .accessibility_label(move || Some(label()))
        .tooltip(
            tooltip()
                .disabled(move || !is_rail())
                .placement(Placement::Right)
                .offset(Points(8.0))
                .delay(120.0)
                .px_2()
                .py_1()
                .rounded(move || theme().radius)
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().popover)
                .shadow_md()
                .child(
                    text(label)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().popover_foreground),
                ),
        )
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_between()
        .w_full()
        .h(px(38.0))
        .style_with(move |s| {
            if is_rail() {
                s.justify_center().px_1()
            } else {
                s.px_2()
            }
        })
        .rounded(move || theme().radius)
        .bg(move || {
            if is_active() {
                theme().sidebar_accent
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .hover(|s| s.bg(move || theme().sidebar_accent))
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(ui_icon(
                    icon,
                    palette_fn,
                    icon_mode_fn,
                    "sidebar-foreground",
                    sidebar_icon_px,
                ))
                .child(when(
                    move || !is_rail(),
                    move || {
                        text(label)
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .number_of_lines(1u32)
                            .text_color(move || theme().sidebar_foreground)
                    },
                )),
        )
        .child(when(
            move || !is_rail(),
            move || {
                let Some(ref count_fn) = count else {
                    return view().into_element();
                };
                let c = count_fn();
                if c == 0 {
                    view().into_element()
                } else {
                    ui_badge(c.to_string(), BadgeTone::Neutral).into_element()
                }
            },
        ))
}

fn nav_item(
    store: AppStore,
    icon: IconId,
    label: impl Fn() -> SharedString + Copy + 'static,
    route: AppRoute,
    count: Option<Box<dyn Fn() -> usize>>,
) -> impl IntoElement {
    let route_check = route.clone();
    sidebar_nav_button(
        store,
        icon,
        label,
        move || store.current_route() == route_check,
        count,
        move || {
            store.selected_folder_id.set(None);
            store.navigate(route.clone());
        },
    )
}

fn local_nav_item(
    store: AppStore,
    icon: IconId,
    label: &'static str,
    filter: LocalMediaFilter,
    count: Option<Box<dyn Fn() -> usize>>,
) -> impl IntoElement {
    sidebar_nav_button(
        store,
        icon,
        move || SharedString::from(label),
        move || {
            store.current_route() == AppRoute::LocalMedia
                && store.local_media_filter.get() == filter
        },
        count,
        move || {
            store.local_media_filter.set(filter);
            store.navigate(AppRoute::LocalMedia);
        },
    )
}

fn recap_nav_item(store: AppStore) -> impl IntoElement {
    sidebar_nav_button(
        store,
        IconId::BarChart,
        || SharedString::from("Year in Review"),
        move || store.current_route() == AppRoute::Recap,
        None,
        move || store.open_year_recap(),
    )
}
