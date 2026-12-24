//! 3-click collapsible navigation rail (`Expanded 174 px -> Rail 54 px -> Hidden 0 px`),
//! hover tooltips in Rail mode, nested folder tree, active profile subscriptions, and
//! privacy/parental status footer.

use ecclesia_tube_core::Subscription;
use nsh_base::{button, theme, tooltip};
use nsh_core::prelude::*;

use crate::state::{AppRoute, AppStore, FolderTreeRow, SettingsCategory, SidebarMode};
use crate::ui::components::{BadgeTone, ui_badge, ui_separator};
use crate::ui::icons::{IconId, ui_icon};
use crate::ui::motion::MOTION_FAST_MS;

/// Renders the collapsible desktop navigation sidebar.
pub(crate) fn sidebar(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let sidebar_icon_px = move || (store.current_icon_size_px() * 0.80).clamp(16.0, 24.0);
    let sub_icon_px = move || (store.current_icon_size_px() * 0.70).clamp(15.0, 22.0);

    let is_rail = move || {
        matches!(store.sidebar_mode.get(), SidebarMode::Rail)
            || store.settings.with(|s| s.appearance.hide_sidebar_labels)
    };

    view()
        .h_full()
        .style_with(move |s| {
            let width = if store.settings.with(|st| st.appearance.hide_sidebar_labels) {
                54.0
            } else {
                match store.sidebar_mode.get() {
                    SidebarMode::Expanded => 174.0,
                    SidebarMode::Rail => 54.0,
                    SidebarMode::Hidden => 0.0,
                }
            };
            s.w(px(width))
        })
        .bg(move || theme().sidebar)
        .border_r_1()
        .border_color(move || theme().sidebar_border)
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
        // Scrollable primary destinations + nested folders & subscribed channels
        .child(
            scroll().flex_1().child(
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
                                !s.distraction.hide_discovery
                                    && !s.distraction.hide_popular_in_sidebar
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
                    // Folders and Subscriptions list (Expanded & Compact modes)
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
                                        let is_sel = move || {
                                            store.selected_folder_id.get().as_ref() == Some(&fid)
                                        };
                                        let indent_px = row_sig
                                            .with_untracked(|r| (r.depth.min(4) as f32) * 12.0);
                                        button()
                                            .tooltip(
                                                tooltip()
                                                    .placement(Placement::Right)
                                                    .offset(Points(8.0))
                                                    .delay(240.0)
                                                    .px_2()
                                                    .py_1()
                                                    .rounded(move || theme().radius)
                                                    .border_1()
                                                    .border_color(move || theme().border)
                                                    .bg(move || theme().popover)
                                                    .shadow_md()
                                                    .child(
                                                        text(move || {
                                                            SharedString::from(
                                                                row_sig.get().folder.name,
                                                            )
                                                        })
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(move || {
                                                            theme().popover_foreground
                                                        }),
                                                    ),
                                            )
                                            .on_press(move || {
                                                let next_id =
                                                    row_sig.with_untracked(|r| r.folder.id.clone());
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
                                                text(move || {
                                                    SharedString::from(row_sig.get().folder.name)
                                                })
                                                .text_xs()
                                                .number_of_lines(1u32)
                                                .text_color(move || theme().sidebar_foreground),
                                            )
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !store.settings.with(|s| {
                                            s.distraction.hide_active_subscriptions_in_sidebar
                                        })
                                    },
                                    move || {
                                        view()
                                            .gap_1()
                                            .child(
                                                text(move || store.tr("nav.channels"))
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().muted_foreground)
                                                    .px_2()
                                                    .pt_2(),
                                            )
                                            .child(each(
                                                move || store.subscriptions.get(),
                                                |s: &Subscription| s.channel_id.as_str().to_owned(),
                                                move |sub_sig, _| {
                                                    button()
                                                        .tooltip(
                                                            tooltip()
                                                                .placement(Placement::Right)
                                                                .offset(Points(8.0))
                                                                .delay(240.0)
                                                                .px_2()
                                                                .py_1()
                                                                .rounded(move || theme().radius)
                                                                .border_1()
                                                                .border_color(move || {
                                                                    theme().border
                                                                })
                                                                .bg(move || theme().popover)
                                                                .shadow_md()
                                                                .child(
                                                                    text(move || {
                                                                        SharedString::from(
                                                                            sub_sig
                                                                                .get()
                                                                                .channel_name,
                                                                        )
                                                                    })
                                                                    .text_xs()
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(move || {
                                                                        theme().popover_foreground
                                                                    }),
                                                                ),
                                                        )
                                                        .on_press(move || {
                                                            let sub = sub_sig.get_untracked();
                                                            store.open_channel(
                                                                sub.channel_id,
                                                                Some(sub.channel_name),
                                                            );
                                                        })
                                                        .flex_row()
                                                        .items_center()
                                                        .gap_2()
                                                        .w_full()
                                                        .px_2()
                                                        .py_1()
                                                        .rounded(move || theme().radius)
                                                        .hover(|s| {
                                                            s.bg(move || theme().sidebar_accent)
                                                        })
                                                        .child(ui_icon(
                                                            IconId::Channels,
                                                            palette_fn,
                                                            icon_mode_fn,
                                                            "muted-foreground",
                                                            sub_icon_px,
                                                        ))
                                                        .child(
                                                            text(move || {
                                                                SharedString::from(
                                                                    sub_sig.get().channel_name,
                                                                )
                                                            })
                                                            .text_xs()
                                                            .number_of_lines(1u32)
                                                            .text_color(move || {
                                                                theme().sidebar_foreground
                                                            }),
                                                        )
                                                },
                                            ))
                                    },
                                ))
                        },
                    )),
            ),
        )
        // Bottom Privacy / Proxy & Parental footer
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
                        .h(px(34.0))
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
        )
}

fn nav_item(
    store: AppStore,
    icon: IconId,
    label: impl Fn() -> SharedString + Copy + 'static,
    route: AppRoute,
    count: Option<Box<dyn Fn() -> usize>>,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();
    let is_rail = move || {
        matches!(store.sidebar_mode.get(), SidebarMode::Rail)
            || store.settings.with(|s| s.appearance.hide_sidebar_labels)
    };
    let route_check = route.clone();
    let is_active = computed(move || store.current_route() == route_check);

    button()
        .accessibility_label(move || Some(label()))
        .selected(move || is_active.get())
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
        .on_press(move || {
            store.selected_folder_id.set(None);
            store.navigate(route.clone());
        })
        .flex_row()
        .items_center()
        .style_with(move |s| {
            if is_rail() {
                s.justify_center().px_1()
            } else {
                s.justify_between().px_2()
            }
        })
        .w_full()
        .h(px(34.0))
        .rounded(move || theme().radius)
        .bg(move || {
            if is_active.get() {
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
                    move || (store.current_icon_size_px() * 0.80).clamp(16.0, 24.0),
                ))
                .child(when(
                    move || !is_rail(),
                    move || {
                        text(label)
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .number_of_lines(1u32)
                            .text_color(move || {
                                if is_active.get() {
                                    theme().sidebar_accent_foreground
                                } else {
                                    theme().sidebar_foreground
                                }
                            })
                    },
                )),
        )
        .child(count.map(|count_fn| {
            let count_rc = std::rc::Rc::new(count_fn);
            let check = count_rc.clone();
            when(
                move || !is_rail() && check() > 0,
                move || {
                    let read = count_rc.clone();
                    ui_badge(
                        move || SharedString::from(read().to_string()),
                        BadgeTone::Neutral,
                    )
                },
            )
        }))
}
