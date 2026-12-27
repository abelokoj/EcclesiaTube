//! Dedicated Local Media Workspace hub for browsing, organizing, and playing local videos,
//! music tracks, spoken audio files, and local playlists directly in pure-native `libmpv`.

use std::path::PathBuf;

use ecclesia_tube_core::{LocalMediaFolder, LocalMediaItem, LocalMediaKind};
use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::state::{AppStore, BrowseLayout, LocalMediaFilter, LocalMediaSort};
use crate::state_media_hub::format_bytes_human;
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, format_duration, ui_badge, ui_button,
    ui_empty_state, ui_icon_button, ui_input, ui_pill_toggle, ui_section_header, ui_separator,
    ui_surface,
};
use crate::ui::icons::{IconId, icon_svg};
use crate::ui::motion::MOTION_INSTANT_MS;
use crate::ui::theme::ThemePalette;

/// Reactive per-tab counts derived from `store.local_media_items` and `store.local_media_folders`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct LocalMediaTabCounts {
    all: usize,
    video: usize,
    music: usize,
    audio: usize,
    favorites: usize,
    recent: usize,
    folders: usize,
}

/// Renders the dedicated Local Media Workspace hub for local videos, music, and audio files.
pub(crate) fn local_media_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let icon_mode_fn = move || store.current_icon_mode();

    let counts_memo = computed(move || {
        let folders = store.local_media_folders.with(Vec::len);
        store.local_media_items.with(|items| {
            let mut counts = LocalMediaTabCounts {
                all: items.len(),
                folders,
                ..LocalMediaTabCounts::default()
            };
            for item in items {
                match item.media_kind {
                    LocalMediaKind::Video => counts.video += 1,
                    LocalMediaKind::Music => counts.music += 1,
                    LocalMediaKind::Audio => counts.audio += 1,
                    LocalMediaKind::Playlist => {}
                }
                if item.is_favorite {
                    counts.favorites += 1;
                }
                if item.last_played_unix.is_some() || item.play_count > 0 {
                    counts.recent += 1;
                }
            }
            counts
        })
    });

    scroll().flex_1().child(
        view()
            .px_5()
            .pt_2()
            .pb_5()
            .gap_3()
            // 1. Header Bar
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(260.0))
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(
                                view()
                                    .w(px(40.0))
                                    .h(px(40.0))
                                    .rounded_lg()
                                    .bg(move || {
                                        theme()
                                            .color("icon-teal")
                                            .unwrap_or_else(|| theme().primary)
                                            .opacity(0.16)
                                    })
                                    .items_center()
                                    .justify_center()
                                    .child(icon_svg(IconId::HardDrive, palette_fn, "icon-teal", 20.0)),
                            )
                            .child(
                                view().flex_1().min_w(px(0.0)).child(ui_section_header(
                                    "Local Media Workspace",
                                    Some(SharedString::from(
                                        "Play local videos, music, and audio files directly in pure-native libmpv with 10-band EQ, Subtitle Studio, and local resume history.",
                                    )),
                                )),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(ui_button(
                                "Open Files...",
                                ButtonVariant::Primary,
                                ControlSize::Sm,
                                move || store.open_local_media_files_picker(),
                            ))
                            .child(ui_button(
                                "Add Folder...",
                                ButtonVariant::Secondary,
                                ControlSize::Sm,
                                move || store.add_local_media_folder_picker(),
                            ))
                            .child(ui_button(
                                move || {
                                    if store.local_media_scanning.get() {
                                        SharedString::from("Scanning...")
                                    } else {
                                        SharedString::from("Rescan")
                                    }
                                },
                                ButtonVariant::Outline,
                                ControlSize::Sm,
                                move || store.rescan_local_media_folders(),
                            ))
                            .child(ui_button(
                                "Year in Review",
                                ButtonVariant::Ghost,
                                ControlSize::Sm,
                                move || store.open_year_recap(),
                            ))
                            .child(ui_button(
                                "Switch to Online",
                                ButtonVariant::Outline,
                                ControlSize::Sm,
                                move || store.switch_to_online_workspace(),
                            )),
                    ),
            )
            // 2. Category Filter Tabs + Live Counts
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(filter_tab_pill(
                        store,
                        counts_memo,
                        "All",
                        LocalMediaFilter::All,
                    ))
                    .child(filter_tab_pill(
                        store,
                        counts_memo,
                        "Videos",
                        LocalMediaFilter::Video,
                    ))
                    .child(filter_tab_pill(
                        store,
                        counts_memo,
                        "Music",
                        LocalMediaFilter::Music,
                    ))
                    .child(filter_tab_pill(
                        store,
                        counts_memo,
                        "Audio",
                        LocalMediaFilter::Audio,
                    ))
                    .child(filter_tab_pill(
                        store,
                        counts_memo,
                        "Favorites",
                        LocalMediaFilter::Favorites,
                    ))
                    .child(filter_tab_pill(
                        store,
                        counts_memo,
                        "Recent",
                        LocalMediaFilter::Recent,
                    ))
                    .child(filter_tab_pill(
                        store,
                        counts_memo,
                        "Folders",
                        LocalMediaFilter::Folders,
                    )),
            )
            // 3. Toolbar Row (Search, Sort Pills, Grid/List Toggle, Grid Zoom Badge)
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
                            .child(
                                ui_input(
                                    store.local_media_search,
                                    "Filter local videos, music, artists, or formats...".to_owned(),
                                    |_| {},
                                )
                                .w(px(300.0)),
                            )
                            .child(when(
                                move || !store.local_media_search.with(|q| q.trim().is_empty()),
                                move || {
                                    ui_button(
                                        "Clear",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.local_media_search.set(String::new()),
                                    )
                                },
                            )),
                    )
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(sort_pill(store, "Recent", LocalMediaSort::Recent))
                                    .child(sort_pill(store, "Title A-Z", LocalMediaSort::TitleAsc))
                                    .child(sort_pill(store, "Size", LocalMediaSort::SizeDesc))
                                    .child(sort_pill(
                                        store,
                                        "Duration",
                                        LocalMediaSort::DurationDesc,
                                    ))
                                    .child(sort_pill(
                                        store,
                                        "Most Played",
                                        LocalMediaSort::MostPlayed,
                                    )),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(ui_icon_button(
                                        IconId::Grid,
                                        "Grid layout",
                                        ControlSize::Sm,
                                        move || {
                                            matches!(
                                                store.local_media_layout.get(),
                                                BrowseLayout::Grid
                                            )
                                        },
                                        palette_fn,
                                        icon_mode_fn,
                                        move || store.local_media_layout.set(BrowseLayout::Grid),
                                    ))
                                    .child(ui_icon_button(
                                        IconId::ListView,
                                        "List layout",
                                        ControlSize::Sm,
                                        move || {
                                            matches!(
                                                store.local_media_layout.get(),
                                                BrowseLayout::List
                                            )
                                        },
                                        palette_fn,
                                        icon_mode_fn,
                                        move || store.local_media_layout.set(BrowseLayout::List),
                                    ))
                                    .child(
                                        button()
                                            .accessibility_label("Reset grid zoom to 100%")
                                            .on_press(move || store.reset_grid_zoom())
                                            .px_2()
                                            .py(px(4.0))
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(move || theme().border)
                                            .bg(move || theme().muted)
                                            .transition_colors()
                                            .duration(MOTION_INSTANT_MS)
                                            .hover(|s| s.bg(move || theme().accent))
                                            .focus_visible(|s| {
                                                s.outline(px(2.0))
                                                    .outline_color(move || theme().ring)
                                            })
                                            .child(
                                                text(move || {
                                                    SharedString::from(format!(
                                                        "{}% (Reset)",
                                                        store.grid_zoom_percent()
                                                    ))
                                                })
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .tabular_nums()
                                                .text_color(move || theme().muted_foreground),
                                            ),
                                    ),
                            ),
                    ),
            )
            .child(ui_separator())
            // 4 & 5. Folders Manager or Local Media Grid / List Content
            .child(dynamic(move || {
                if store.local_media_filter.get() == LocalMediaFilter::Folders {
                    return render_folders_manager(store, palette_fn);
                }

                let items = store.filtered_local_media_items();
                if items.is_empty() {
                    return render_media_empty_state(store, palette_fn);
                }

                match store.local_media_layout.get() {
                    BrowseLayout::Grid => render_media_grid(store, items, palette_fn),
                    BrowseLayout::List => render_media_list(store, items, palette_fn),
                }
            })),
    )
}

fn filter_tab_pill(
    store: AppStore,
    counts: Memo<LocalMediaTabCounts>,
    label: &'static str,
    filter: LocalMediaFilter,
) -> impl IntoElement {
    ui_pill_toggle(
        move || {
            let c = counts.get();
            let count = match filter {
                LocalMediaFilter::All => c.all,
                LocalMediaFilter::Video => c.video,
                LocalMediaFilter::Music => c.music,
                LocalMediaFilter::Audio => c.audio,
                LocalMediaFilter::Favorites => c.favorites,
                LocalMediaFilter::Recent => c.recent,
                LocalMediaFilter::Folders => c.folders,
            };
            SharedString::from(format!("{label} ({count})"))
        },
        move || {
            if store.local_media_filter.get() == filter {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.local_media_filter.set(filter),
    )
}

fn sort_pill(store: AppStore, label: &'static str, sort: LocalMediaSort) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.local_media_sort.get() == sort {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.local_media_sort.set(sort),
    )
}

fn render_folders_manager(
    store: AppStore,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> AnyElement {
    let folders = store.local_media_folders.get();
    if folders.is_empty() {
        return view()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .child(ui_empty_state(
                IconId::FolderOpen,
                "No local media folders added yet",
                "Add folders containing your videos, music, or audio recordings to scan and index them automatically.",
                palette_fn,
            ))
            .child(ui_button(
                "Add Folder...",
                ButtonVariant::Primary,
                ControlSize::Md,
                move || store.add_local_media_folder_picker(),
            ))
            .into_element();
    }

    let all_items = store.local_media_items.get();
    let mut col = view().gap_3();
    for folder in folders {
        let count = count_items_in_folder(&all_items, &folder.path);
        col = col.child(render_folder_card(store, folder, count, palette_fn));
    }
    col.into_element()
}

fn render_folder_card(
    store: AppStore,
    folder: LocalMediaFolder,
    indexed_count: usize,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> impl IntoElement {
    let rescan_path = folder.path.clone();
    let remove_path = folder.path.clone();
    let count_badge = if indexed_count == 1 {
        "1 item".to_owned()
    } else {
        format!("{indexed_count} items")
    };

    ui_surface()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            view()
                .flex_1()
                .min_w(px(220.0))
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    view()
                        .w(px(40.0))
                        .h(px(40.0))
                        .rounded_lg()
                        .bg(move || {
                            theme()
                                .color("icon-violet")
                                .unwrap_or_else(|| theme().primary)
                                .opacity(0.15)
                        })
                        .items_center()
                        .justify_center()
                        .child(icon_svg(
                            IconId::FolderOpen,
                            palette_fn,
                            "icon-violet",
                            20.0,
                        )),
                )
                .child(
                    view()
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
                                    text(folder.label)
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(ui_badge(count_badge, BadgeTone::Neutral)),
                        )
                        .child(
                            text(folder.path)
                                .text_xs()
                                .number_of_lines(1u32)
                                .truncate()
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
                    "Rescan",
                    ButtonVariant::Outline,
                    ControlSize::Xs,
                    move || store.scan_single_local_folder(PathBuf::from(&rescan_path)),
                ))
                .child(ui_button(
                    "Remove",
                    ButtonVariant::Danger,
                    ControlSize::Xs,
                    move || store.remove_local_media_folder(&remove_path),
                )),
        )
}

fn render_media_empty_state(
    store: AppStore,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> AnyElement {
    let has_any_items = !store.local_media_items.with(Vec::is_empty);
    let (title, hint) = if has_any_items {
        (
            "No matching local media found",
            "Try clearing your search filter, switching category tabs, or opening additional local files.",
        )
    } else {
        (
            "Your Local Media Workspace is ready",
            "Open local videos, music, or audio files directly in libmpv, or add folders to build a searchable local library with resume history.",
        )
    };

    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_3()
        .child(ui_empty_state(IconId::HardDrive, title, hint, palette_fn))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap_2()
                .child(ui_button(
                    "Open Media Files...",
                    ButtonVariant::Primary,
                    ControlSize::Md,
                    move || store.open_local_media_files_picker(),
                ))
                .child(ui_button(
                    "Add Folder...",
                    ButtonVariant::Secondary,
                    ControlSize::Md,
                    move || store.add_local_media_folder_picker(),
                ))
                .child(has_any_items.then(|| {
                    ui_button(
                        "Show All Local Media",
                        ButtonVariant::Outline,
                        ControlSize::Md,
                        move || {
                            store.local_media_search.set(String::new());
                            store.local_media_filter.set(LocalMediaFilter::All);
                        },
                    )
                })),
        )
        .into_element()
}

fn render_media_grid(
    store: AppStore,
    items: Vec<LocalMediaItem>,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> AnyElement {
    let mut grid = view().flex_row().flex_wrap().gap_3();
    for item in items {
        grid = grid.child(render_local_media_grid_card(store, item, palette_fn));
    }
    grid.into_element()
}

fn render_local_media_grid_card(
    store: AppStore,
    item: LocalMediaItem,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> impl IntoElement {
    let kind_icon = media_kind_icon(item.media_kind);
    let tint_token = media_kind_tint_token(item.media_kind);
    let badge_tone = media_kind_badge_tone(item.media_kind);
    let ext_label = format_extension_label(&item.extension);
    let subtitle = format_metadata_line(&item);
    let size_label = format_bytes_human(item.file_size_bytes);
    let plays_label = format_play_count(item.play_count);
    let duration_label = item.duration_secs.map(format_duration);
    let resume_ratio = compute_resume_ratio(&item);
    let resume_label =
        (item.resume_secs > 0).then(|| format!("Resume {}", format_duration(item.resume_secs)));

    let is_favorite = item.is_favorite;
    let fav_id = item.id.clone();
    let title_for_banner = SharedString::from(format!("Play {}", item.title));
    let title_for_body = title_for_banner.clone();
    let display_title = item.title.clone();
    let item_banner_play = item.clone();
    let item_body_play = item;

    view()
        .w(move || Length::from(px(local_card_width_px(store))))
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .overflow_hidden()
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(|s| s.border_color(move || theme().ring))
        // 16:9 visual banner header tinted subtly per media kind
        .child(
            view()
                .w_full()
                .h(move || Length::from(px(local_banner_height_px(store))))
                .relative()
                .overflow_hidden()
                .bg(move || {
                    theme()
                        .color(tint_token)
                        .unwrap_or_else(|| theme().primary)
                        .opacity(0.14)
                })
                .child(
                    button()
                        .accessibility_label(title_for_banner)
                        .on_press(move || store.play_local_media_item(&item_banner_play))
                        .w_full()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .transition_colors()
                        .duration(MOTION_INSTANT_MS)
                        .hover(move |s| {
                            s.bg(move || {
                                theme()
                                    .color(tint_token)
                                    .unwrap_or_else(|| theme().primary)
                                    .opacity(0.22)
                            })
                        })
                        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                        .child(
                            view()
                                .w(px(48.0))
                                .h(px(48.0))
                                .rounded_full()
                                .bg(move || {
                                    theme()
                                        .color(tint_token)
                                        .unwrap_or_else(|| theme().primary)
                                        .opacity(0.20)
                                })
                                .items_center()
                                .justify_center()
                                .child(icon_svg(kind_icon, palette_fn, tint_token, 24.0)),
                        ),
                )
                .child(
                    view()
                        .absolute()
                        .top_2()
                        .left_2()
                        .child(ui_badge(ext_label, badge_tone)),
                )
                .child(
                    view()
                        .absolute()
                        .top_2()
                        .right_2()
                        .child(favorite_star_button(store, fav_id, is_favorite, palette_fn)),
                )
                .child(duration_label.map(|dur| {
                    view().absolute().bottom_2().right_2().child(
                        view()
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
                                text(dur)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tabular_nums()
                                    .text_color(move || {
                                        theme()
                                            .color("hud-foreground")
                                            .unwrap_or_else(|| theme().primary_foreground)
                                    }),
                            ),
                    )
                }))
                .child(resume_ratio.map(|ratio| {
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
                        .child(view().h_full().w(relative(ratio)).bg(move || {
                            theme()
                                .color("progress-watched")
                                .unwrap_or_else(|| theme().primary)
                        }))
                })),
        )
        // Clickable card body with title, artist/album, size, play count, and resume hint
        .child(
            button()
                .accessibility_label(title_for_body)
                .on_press(move || store.play_local_media_item(&item_body_play))
                .w_full()
                .items_start()
                .p_3()
                .gap_1()
                .transition_colors()
                .duration(MOTION_INSTANT_MS)
                .hover(|s| s.bg(move || theme().accent.opacity(0.35)))
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(
                    text(display_title)
                        .w_full()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .number_of_lines(2u32)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text(subtitle)
                        .w_full()
                        .text_xs()
                        .number_of_lines(1u32)
                        .truncate()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .pt_1()
                        .child(
                            text(size_label)
                                .text_size(px(11.0))
                                .tabular_nums()
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(resume_label.map(|res| {
                                    text(res)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .tabular_nums()
                                        .text_color(move || theme().primary)
                                }))
                                .child(
                                    text(plays_label)
                                        .text_size(px(11.0))
                                        .tabular_nums()
                                        .text_color(move || theme().muted_foreground),
                                ),
                        ),
                ),
        )
}

fn render_media_list(
    store: AppStore,
    items: Vec<LocalMediaItem>,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> AnyElement {
    let mut col = view().gap_2();
    for item in items {
        col = col.child(render_local_media_list_row(store, item, palette_fn));
    }
    col.into_element()
}

fn render_local_media_list_row(
    store: AppStore,
    item: LocalMediaItem,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> impl IntoElement {
    let kind_icon = media_kind_icon(item.media_kind);
    let tint_token = media_kind_tint_token(item.media_kind);
    let badge_tone = media_kind_badge_tone(item.media_kind);
    let kind_ext_label = format!(
        "{} / {}",
        item.media_kind.display_label(),
        format_extension_label(&item.extension)
    );
    let subtitle = format_metadata_line(&item);
    let size_label = format_bytes_human(item.file_size_bytes);
    let plays_label = format_play_count(item.play_count);
    let duration_label = item.duration_secs.map(format_duration);
    let resume_ratio = compute_resume_ratio(&item);

    let is_favorite = item.is_favorite;
    let fav_id = item.id.clone();
    let display_title = item.title.clone();
    let row_play_label = SharedString::from(format!("Play {}", item.title));
    let item_row_play = item.clone();
    let item_btn_play = item;

    ui_surface()
        .p_3()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(|s| s.border_color(move || theme().ring))
        .child(
            button()
                .accessibility_label(row_play_label)
                .on_press(move || store.play_local_media_item(&item_row_play))
                .flex_1()
                .min_w(px(220.0))
                .flex_row()
                .items_center()
                .gap_3()
                .rounded_md()
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(
                    view()
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded_md()
                        .bg(move || {
                            theme()
                                .color(tint_token)
                                .unwrap_or_else(|| theme().primary)
                                .opacity(0.16)
                        })
                        .items_center()
                        .justify_center()
                        .child(icon_svg(kind_icon, palette_fn, tint_token, 18.0)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1()
                        .child(
                            text(display_title)
                                .w_full()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .number_of_lines(1u32)
                                .truncate()
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text(subtitle)
                                .w_full()
                                .text_xs()
                                .number_of_lines(1u32)
                                .truncate()
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(resume_ratio.map(|ratio| {
                            view()
                                .w(px(140.0))
                                .h(px(3.0))
                                .rounded_full()
                                .overflow_hidden()
                                .bg(move || {
                                    theme()
                                        .color("progress-track")
                                        .unwrap_or_else(|| theme().muted)
                                })
                                .child(view().h_full().w(relative(ratio)).bg(move || {
                                    theme()
                                        .color("progress-watched")
                                        .unwrap_or_else(|| theme().primary)
                                }))
                        })),
                ),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(ui_badge(kind_ext_label, badge_tone))
                .child(duration_label.map(|dur| {
                    text(dur)
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground)
                }))
                .child(
                    text(size_label)
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(plays_label)
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                )
                .child(favorite_star_button(store, fav_id, is_favorite, palette_fn))
                .child(ui_button(
                    "Play",
                    ButtonVariant::Primary,
                    ControlSize::Xs,
                    move || store.play_local_media_item(&item_btn_play),
                )),
        )
}

fn favorite_star_button(
    store: AppStore,
    item_id: String,
    is_favorite: bool,
    palette_fn: impl Fn() -> ThemePalette + Copy + 'static,
) -> impl IntoElement {
    let acc_label = if is_favorite {
        "Remove from favorites"
    } else {
        "Add to favorites"
    };
    let icon_token = if is_favorite {
        "icon-amber"
    } else {
        "muted-foreground"
    };

    button()
        .accessibility_label(acc_label)
        .selected(move || is_favorite)
        .on_press(move || store.toggle_local_media_favorite(&item_id))
        .w(px(30.0))
        .h(px(30.0))
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(move || {
            if is_favorite {
                theme()
                    .color("icon-amber")
                    .unwrap_or_else(|| theme().primary)
                    .opacity(0.65)
            } else {
                theme().border
            }
        })
        .bg(move || {
            if is_favorite {
                theme()
                    .color("icon-amber")
                    .unwrap_or_else(|| theme().primary)
                    .opacity(0.18)
            } else {
                theme().card.opacity(0.86)
            }
        })
        .transition_colors()
        .duration(MOTION_INSTANT_MS)
        .hover(move |s| {
            s.bg(move || {
                if is_favorite {
                    theme()
                        .color("icon-amber")
                        .unwrap_or_else(|| theme().primary)
                        .opacity(0.28)
                } else {
                    theme().accent
                }
            })
        })
        .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
        .child(icon_svg(IconId::Star, palette_fn, icon_token, 15.0))
}

fn local_card_width_px(store: AppStore) -> f32 {
    let zoom = f32::from(store.grid_zoom_percent());
    (250.0 * zoom / 100.0).clamp(170.0, 440.0)
}

fn local_banner_height_px(store: AppStore) -> f32 {
    (local_card_width_px(store) * 9.0 / 16.0).round()
}

const fn media_kind_icon(kind: LocalMediaKind) -> IconId {
    match kind {
        LocalMediaKind::Video => IconId::Play,
        LocalMediaKind::Music => IconId::MusicNote,
        LocalMediaKind::Audio => IconId::AudioOnly,
        LocalMediaKind::Playlist => IconId::Playlists,
    }
}

const fn media_kind_tint_token(kind: LocalMediaKind) -> &'static str {
    match kind {
        LocalMediaKind::Video => "icon-coral",
        LocalMediaKind::Music => "icon-violet",
        LocalMediaKind::Audio => "icon-teal",
        LocalMediaKind::Playlist => "icon-amber",
    }
}

const fn media_kind_badge_tone(kind: LocalMediaKind) -> BadgeTone {
    match kind {
        LocalMediaKind::Video => BadgeTone::Primary,
        LocalMediaKind::Music => BadgeTone::Success,
        LocalMediaKind::Audio => BadgeTone::Neutral,
        LocalMediaKind::Playlist => BadgeTone::Warning,
    }
}

fn format_extension_label(ext: &str) -> String {
    let trimmed = ext.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        "MEDIA".to_owned()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

fn format_metadata_line(item: &LocalMediaItem) -> String {
    let artist = item.artist.trim();
    let album = item.album.trim();
    match (!artist.is_empty(), !album.is_empty()) {
        (true, true) => format!("{artist} - {album}"),
        (true, false) => artist.to_owned(),
        (false, true) => album.to_owned(),
        (false, false) => format!("Local {}", item.media_kind.display_label()),
    }
}

fn format_play_count(play_count: u64) -> String {
    if play_count == 1 {
        "1 play".to_owned()
    } else {
        format!("{play_count} plays")
    }
}

fn compute_resume_ratio(item: &LocalMediaItem) -> Option<f32> {
    if item.resume_secs == 0 {
        return None;
    }
    let ratio = match item.duration_secs {
        Some(dur) if dur > 0 => (item.resume_secs as f32 / dur as f32).clamp(0.05, 1.0),
        _ => 0.35,
    };
    Some(ratio)
}

fn count_items_in_folder(items: &[LocalMediaItem], folder_path: &str) -> usize {
    items
        .iter()
        .filter(|item| item.folder_path == folder_path)
        .count()
}
