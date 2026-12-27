//! Library views: Ephemeral Watch Queue (SQLite-synced), Saved Playlists full CRUD + Undo,
//! Remote Public Playlist viewer, Searchable Watch History + Local Watch Time Analytics, and
//! Real Offline Downloads / Offline Library with live speed/ETA and direct `libmpv` playback.
//!
//! Renders airy borderless `CinemaModern` cards, soft pills, `16:9` row thumbnails, and
//! blue timestamp pills by default, while retaining `ClassicDesktop` bordered cards when chosen.

use std::time::{SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::{
    DownloadStatus, HistorySort, PlaylistId, UiLayoutStyle, VideoSummary, WatchedProgressMode,
};
use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::state::{
    AppStore, BrowseLayout, PlaylistDurationStats, PlaylistSort, SettingsCategory,
    format_playlist_total_time,
};
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, format_duration, ui_badge, ui_button, ui_empty_state,
    ui_icon_button, ui_input, ui_progress_bar, ui_section_header, ui_separator,
    ui_soft_pill_button, ui_solid_pill_button, ui_surface, ui_timestamp_pill,
};
use crate::ui::icons::{IconId, icon_svg};
use crate::views::browse::render_video_card;

/// Renders the Ephemeral Watch Queue view (Play Next, reorder, shuffle, loop, reverse,
/// promote to playlist, clear), synced continuously with SQLite.
pub(crate) fn queue_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let is_modern_memo = computed(move || store.ui_layout_style() == UiLayoutStyle::CinemaModern);

    scroll().flex_1().child(
        view()
            .px_5()
            .pt_2()
            .pb_5()
            .gap_3()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(ui_section_header(
                        move || store.tr("nav.queue"),
                        Some(SharedString::from(
                            "Ephemeral session queue separate from your saved Playlists. Reorder, shuffle, loop, or promote to a Playlist.",
                        )),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(lib_action_button(store, "Play Next", false, move || {
                                store.play_next_in_queue();
                            }))
                            .child(lib_filter_pill(
                                store,
                                "Shuffle",
                                move || store.queue_shuffle.get(),
                                move || {
                                    let next = !store.queue_shuffle.get_untracked();
                                    store.set_queue_shuffle(next);
                                },
                            ))
                            .child(lib_filter_pill(
                                store,
                                "Loop",
                                move || store.queue_loop.get(),
                                move || {
                                    let next = !store.queue_loop.get_untracked();
                                    store.set_queue_loop(next);
                                },
                            ))
                            .child(lib_action_button(store, "Reverse", false, move || {
                                store.reverse_queue();
                            }))
                            .child(lib_action_button(
                                store,
                                "Promote to Playlist",
                                true,
                                move || store.promote_queue_to_playlist(),
                            ))
                            .child(ui_button(
                                "Clear Queue",
                                ButtonVariant::Outline,
                                ControlSize::Sm,
                                move || store.clear_queue(),
                            )),
                    ),
            )
            .child(dynamic(move || {
                let items = store.watch_queue.get();
                let is_modern = is_modern_memo.get();
                if items.is_empty() {
                    return ui_empty_state(
                        IconId::Queue,
                        "Your session Watch Queue is empty",
                        "Click the Queue or Play Next button on any video card or Watch page to build an ephemeral Up Next queue.",
                        palette_fn,
                    )
                    .into_element();
                }

                let q_stats = store.compute_videos_duration_stats(&items);
                let mut col = view()
                    .gap_2()
                    .child((q_stats.total_secs > 0).then(|| {
                        render_playlist_duration_bar(store, q_stats, is_modern)
                    }));
                for (idx, item) in items.into_iter().enumerate() {
                    let play_v = item.clone();
                    let next_v = item.clone();
                    let pl_v = item.clone();
                    let dur_label = item
                        .duration_secs
                        .map(format_duration)
                        .unwrap_or_else(|| "LIVE".to_owned());
                    let blur_thumbs = store
                        .settings
                        .with_untracked(|s| s.distraction.blur_thumbnails);

                    col = col.child(
                        lib_row_surface(is_modern)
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
                                    .on_press(move || store.open_watch(play_v.clone()))
                                    .child(ui_badge(format!("#{}", idx + 1), BadgeTone::Primary))
                                    .child(is_modern.then(|| {
                                        lib_row_thumbnail(
                                            store,
                                            item.thumbnail_url.clone(),
                                            dur_label.clone(),
                                            blur_thumbs,
                                        )
                                    }))
                                    .child(
                                        view()
                                            .flex_1()
                                            .gap_1()
                                            .child(
                                                text(item.title)
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().card_foreground),
                                            )
                                            .child(
                                                text(item.channel_name)
                                                    .text_xs()
                                                    .text_color(move || theme().muted_foreground),
                                            ),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child((!is_modern).then(|| {
                                        ui_badge(dur_label, BadgeTone::Neutral)
                                    }))
                                    .child(ui_button(
                                        "Play Next",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.play_next_insert(next_v.clone()),
                                    ))
                                    .child(ui_button(
                                        "+ Playlist",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.open_playlist_picker(pl_v.clone()),
                                    ))
                                    .child(ui_button(
                                        "Up",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.move_queue_item(idx, true),
                                    ))
                                    .child(ui_button(
                                        "Down",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.move_queue_item(idx, false),
                                    ))
                                    .child(ui_button(
                                        "Remove",
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || store.remove_from_queue(idx),
                                    )),
                            ),
                    );
                }
                col.into_element()
            })),
    )
}

/// Renders the Saved Playlists manager with full CRUD (reorder Up/Down, remove + Undo toast,
/// rename/edit description, delete, Remove Watched, in-playlist search filter, Play All /
/// Shuffle / Loop / Reverse controls, `.txt` & JSON export/import, and Add-to-Playlist picker).
pub(crate) fn playlists_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let playlist_filter: Signal<String> = signal(String::new());
    let editing_playlist: Signal<Option<PlaylistId>> = signal(None);
    let edit_title_draft: Signal<String> = signal(String::new());
    let edit_desc_draft: Signal<String> = signal(String::new());

    scroll().flex_1().child(
        view()
            .px_5()
            .pt_2()
            .pb_5()
            .gap_3()
            .child(ui_section_header(
                move || store.tr("nav.playlists"),
                Some(SharedString::from(
                    "Persistent local playlists stored in SQLite WAL with reordering, filtering, playback controls, and portable export.",
                )),
            ))
            // Undo banner after removing an entry from a playlist
            .child(dynamic(move || {
                let undo = store.removed_playlist_undo.get()?;
                Some(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || theme().primary)
                        .bg(move || theme().accent)
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(icon_svg(IconId::Undo, palette_fn, "primary", 15.0))
                                .child(
                                    text(format!(
                                        "Removed \"{}\" from playlist.",
                                        undo.entry.video.title
                                    ))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().accent_foreground),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(ui_button(
                                    "Undo Remove",
                                    ButtonVariant::Primary,
                                    ControlSize::Xs,
                                    move || store.undo_remove_playlist_item(),
                                ))
                                .child(ui_button(
                                    "Dismiss",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || store.removed_playlist_undo.set(None),
                                )),
                        ),
                )
            }))
            // Create new playlist bar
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
                            .child(
                                ui_input(
                                    store.new_playlist_name,
                                    "New local playlist name...".to_owned(),
                                    move |_| store.create_playlist(),
                                )
                                .w(px(260.0)),
                            )
                            .child(lib_action_button(
                                store,
                                "Create Playlist",
                                true,
                                move || store.create_playlist(),
                            ))
                            .child(lib_action_button(
                                store,
                                "Import YouTube",
                                false,
                                move || store.import_youtube_export_from_file(),
                            ))
                            .child(lib_action_button(
                                store,
                                "Import FreeShow",
                                false,
                                move || store.import_freeshow_export_from_file(),
                            )),
                    )
                    .child(
                        ui_input(
                            playlist_filter,
                            "Filter videos in selected playlist...".to_owned(),
                            |_| {},
                        )
                        .w(px(260.0)),
                    ),
            )
            // Inline Rename & Edit Description form
            .child(when(
                move || editing_playlist.with(Option::is_some),
                move || {
                    ui_surface()
                        .gap_2()
                        .child(
                            text("Edit Playlist Title & Description")
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        edit_title_draft,
                                        "Playlist title...".to_owned(),
                                        |_| {},
                                    )
                                    .w(px(240.0)),
                                )
                                .child(
                                    ui_input(
                                        edit_desc_draft,
                                        "Playlist description...".to_owned(),
                                        |_| {},
                                    )
                                    .flex_1(),
                                )
                                .child(ui_button(
                                    "Save Changes",
                                    ButtonVariant::Primary,
                                    ControlSize::Sm,
                                    move || {
                                        if let Some(pid) = editing_playlist.get_untracked() {
                                            store.rename_playlist(
                                                &pid,
                                                edit_title_draft.get_untracked(),
                                                edit_desc_draft.get_untracked(),
                                            );
                                            editing_playlist.set(None);
                                        }
                                    },
                                ))
                                .child(ui_button(
                                    "Cancel",
                                    ButtonVariant::Ghost,
                                    ControlSize::Sm,
                                    move || editing_playlist.set(None),
                                )),
                        )
                },
            ))
            .child(
                view()
                    .flex_row()
                    .items_start()
                    .gap_4()
                    // Left playlist sidebar list
                    .child(
                        view().w(px(268.0)).gap_2().child(dynamic(move || {
                            let selected = store.active_playlist_id.get();
                            let is_modern = store.ui_layout_style() == UiLayoutStyle::CinemaModern;
                            let blur_thumbs = store
                                .settings
                                .with_untracked(|s| s.distraction.blur_thumbnails);
                            let entries_map = store.playlist_entries.get();
                            let mut col = view().gap_2();
                            for pl in store.playlists.get() {
                                let pid = pl.id.clone();
                                let is_cur = selected.as_ref() == Some(&pid);
                                let pl_entries = entries_map
                                    .get(pl.id.as_str())
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[]);
                                let cover_thumb = pl.thumbnail_url.clone().or_else(|| {
                                    pl_entries
                                        .first()
                                        .and_then(|e| e.video.thumbnail_url.clone())
                                });
                                let stats = store.compute_playlist_duration_stats(pl_entries);
                                let meta_sub = if stats.total_secs > 0 {
                                    Some(SharedString::from(format_playlist_total_time(
                                        stats.total_secs,
                                    )))
                                } else if pl.is_protected {
                                    Some(SharedString::from("Built-in"))
                                } else {
                                    None
                                };
                                col = col.child(
                                    button()
                                        .on_press(move || {
                                            store.active_playlist_id.set(Some(pid.clone()));
                                        })
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .p_2()
                                        .gap_2()
                                        .rounded_xl()
                                        .border_1()
                                        .border_color(move || {
                                            if is_modern {
                                                AdaptiveColor::TRANSPARENT
                                            } else if is_cur {
                                                theme().primary
                                            } else {
                                                theme().border
                                            }
                                        })
                                        .bg(move || {
                                            if is_cur {
                                                theme().accent
                                            } else {
                                                theme().card
                                            }
                                        })
                                        .child(
                                            view()
                                                .w(px(52.0))
                                                .h(px(30.0))
                                                .rounded_md()
                                                .overflow_hidden()
                                                .relative()
                                                .bg(move || theme().muted)
                                                .items_center()
                                                .justify_center()
                                                .child(icon_svg(
                                                    IconId::Playlists,
                                                    palette_fn,
                                                    "muted-foreground",
                                                    14.0,
                                                ))
                                                .child(match (cover_thumb, blur_thumbs) {
                                                    (Some(url), false) => Some(
                                                        image(url)
                                                            .absolute()
                                                            .inset_0()
                                                            .w_full()
                                                            .h_full()
                                                            .object_fit(ResizeMode::Cover),
                                                    ),
                                                    _ => None,
                                                }),
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .gap_1()
                                                .child(
                                                    text(pl.title)
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .number_of_lines(1u32)
                                                        .text_color(move || {
                                                            theme().card_foreground
                                                        }),
                                                )
                                                .child(meta_sub.map(|sub| {
                                                    text(sub)
                                                        .text_xs()
                                                        .tabular_nums()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        })
                                                })),
                                        )
                                        .child(ui_badge(
                                            pl.item_count.to_string(),
                                            BadgeTone::Neutral,
                                        )),
                                );
                            }
                            col
                        })),
                    )
                    // Right active playlist detail
                    .child(
                        view().flex_1().gap_3().child(dynamic(move || {
                            let Some(active_id) = store.active_playlist_id.get() else {
                                return ui_empty_state(
                                    IconId::Playlists,
                                    "Select a playlist",
                                    "Choose a playlist on the left or create a new local playlist.",
                                    palette_fn,
                                )
                                .into_element();
                            };

                            let is_modern = store.ui_layout_style() == UiLayoutStyle::CinemaModern;
                            let blur_thumbs = store
                                .settings
                                .with_untracked(|s| s.distraction.blur_thumbnails);
                            let active_summary = store
                                .playlists
                                .with(|pls| pls.iter().find(|p| p.id == active_id).cloned());
                            let sort = store.playlist_sort.get();
                            let query = playlist_filter.get().trim().to_ascii_lowercase();

                            let raw_entries = store.playlist_entries.with(|map| {
                                map.get(active_id.as_str()).cloned().unwrap_or_default()
                            });

                            let mut entries: Vec<(usize, ecclesia_tube_core::PlaylistEntry)> =
                                raw_entries
                                    .into_iter()
                                    .enumerate()
                                    .filter(|(_, e)| {
                                        query.is_empty()
                                            || e.video.title.to_ascii_lowercase().contains(&query)
                                            || e.video
                                                .channel_name
                                                .to_ascii_lowercase()
                                                .contains(&query)
                                    })
                                    .collect();

                            match sort {
                                PlaylistSort::Custom => {
                                    entries.sort_by_key(|(_, e)| e.position);
                                }
                                PlaylistSort::DateAddedNewest => {
                                    entries
                                        .sort_by_key(|(_, a)| std::cmp::Reverse(a.added_at_unix));
                                }
                                PlaylistSort::DateAddedOldest => {
                                    entries.sort_by_key(|(_, a)| a.added_at_unix);
                                }
                                PlaylistSort::TitleAsc => {
                                    entries
                                        .sort_by(|(_, a), (_, b)| a.video.title.cmp(&b.video.title));
                                }
                                PlaylistSort::TitleDesc => {
                                    entries
                                        .sort_by(|(_, a), (_, b)| b.video.title.cmp(&a.video.title));
                                }
                                PlaylistSort::DurationAsc => {
                                    entries.sort_by_key(|(_, a)| a.video.duration_secs);
                                }
                                PlaylistSort::DurationDesc => {
                                    entries.sort_by_key(|(_, a)| {
                                        std::cmp::Reverse(a.video.duration_secs)
                                    });
                                }
                                PlaylistSort::ChannelAsc => {
                                    entries.sort_by(|(_, a), (_, b)| {
                                        a.video.channel_name.cmp(&b.video.channel_name)
                                    });
                                }
                            }

                            let videos_for_play: Vec<VideoSummary> =
                                entries.iter().map(|(_, e)| e.video.clone()).collect();
                            let entries_for_stats: Vec<ecclesia_tube_core::PlaylistEntry> =
                                entries.iter().map(|(_, e)| e.clone()).collect();
                            let duration_stats =
                                store.compute_playlist_duration_stats(&entries_for_stats);
                            let videos_for_shuffle = videos_for_play.clone();
                            let videos_for_reverse = videos_for_play.clone();
                            let videos_for_queue = videos_for_play.clone();

                            let pid_edit = active_id.clone();
                            let pid_combine = active_id.clone();
                            let pid_del = active_id.clone();
                            let pid_dedup = active_id.clone();
                            let pid_watched = active_id.clone();
                            let pid_txt_exp = active_id.clone();
                            let pid_json_exp = active_id.clone();
                            let pid_txt_imp = active_id.clone();

                            let pl_title = active_summary
                                .as_ref()
                                .map(|p| p.title.clone())
                                .unwrap_or_else(|| active_id.as_str().to_owned());
                            let pl_desc = active_summary
                                .as_ref()
                                .map(|p| p.description.clone())
                                .unwrap_or_default();
                            let is_protected =
                                active_summary.as_ref().is_some_and(|p| p.is_protected);
                            let pl_title_edit = pl_title.clone();
                            let pl_desc_edit = pl_desc.clone();

                            let mut detail = view()
                                .gap_3()
                                .child(
                                    lib_row_surface(is_modern)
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
                                                        .gap_1()
                                                        .child(
                                                            text(pl_title)
                                                                .text_base()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(move || {
                                                                    theme().card_foreground
                                                                }),
                                                        )
                                                        .child((!pl_desc.trim().is_empty()).then(
                                                            || {
                                                                text(pl_desc)
                                                                    .text_xs()
                                                                    .text_color(move || {
                                                                        theme().muted_foreground
                                                                    })
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    view()
                                                        .flex_row()
                                                        .flex_wrap()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(lib_action_button(
                                                            store,
                                                            "+ Combine Playlist...",
                                                            false,
                                                            move || {
                                                                store
                                                                    .open_combine_into_playlist_modal(
                                                                        pid_combine.clone(),
                                                                    );
                                                            },
                                                        ))
                                                        .child(ui_button(
                                                            "Rename / Edit",
                                                            ButtonVariant::Outline,
                                                            ControlSize::Xs,
                                                            move || {
                                                                edit_title_draft
                                                                    .set(pl_title_edit.clone());
                                                                edit_desc_draft
                                                                    .set(pl_desc_edit.clone());
                                                                editing_playlist
                                                                    .set(Some(pid_edit.clone()));
                                                            },
                                                        ))
                                                        .child((!is_protected).then(|| {
                                                            ui_button(
                                                                "Delete Playlist",
                                                                ButtonVariant::Danger,
                                                                ControlSize::Xs,
                                                                move || {
                                                                    store.delete_playlist(&pid_del);
                                                                },
                                                            )
                                                        })),
                                                ),
                                        )
                                        // Live Playlist Time Calculator (Total / Remaining / Speed)
                                        .child(render_playlist_duration_bar(
                                            store,
                                            duration_stats,
                                            is_modern,
                                        ))
                                        // Playback controls
                                        .child(
                                            view()
                                                .flex_row()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .child(lib_action_button(
                                                    store,
                                                    "Play All",
                                                    true,
                                                    move || {
                                                        play_video_list(
                                                            store,
                                                            &videos_for_play,
                                                            false,
                                                            false,
                                                        );
                                                    },
                                                ))
                                                .child(lib_action_button(
                                                    store,
                                                    "Shuffle",
                                                    false,
                                                    move || {
                                                        play_video_list(
                                                            store,
                                                            &videos_for_shuffle,
                                                            true,
                                                            false,
                                                        );
                                                    },
                                                ))
                                                .child(lib_filter_pill(
                                                    store,
                                                    "Loop",
                                                    move || store.queue_loop.get(),
                                                    move || {
                                                        let next = !store.queue_loop.get_untracked();
                                                        store.set_queue_loop(next);
                                                    },
                                                ))
                                                .child(lib_action_button(
                                                    store,
                                                    "Reverse Play",
                                                    false,
                                                    move || {
                                                        play_video_list(
                                                            store,
                                                            &videos_for_reverse,
                                                            false,
                                                            true,
                                                        );
                                                    },
                                                ))
                                                .child(lib_action_button(
                                                    store,
                                                    "Queue All",
                                                    false,
                                                    move || {
                                                        for v in &videos_for_queue {
                                                            store.enqueue_video(v.clone());
                                                        }
                                                    },
                                                )),
                                        )
                                        // Maintenance & Export controls
                                        .child(
                                            view()
                                                .flex_row()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_1()
                                                .child(ui_button(
                                                    "Remove Watched Videos",
                                                    ButtonVariant::Outline,
                                                    ControlSize::Xs,
                                                    move || {
                                                        store.remove_watched_from_playlist(
                                                            &pid_watched,
                                                        );
                                                    },
                                                ))
                                                .child(ui_button(
                                                    "Remove Duplicates",
                                                    ButtonVariant::Outline,
                                                    ControlSize::Xs,
                                                    move || store.deduplicate_playlist(&pid_dedup),
                                                ))
                                                .child(ui_button(
                                                    "Export .txt URLs",
                                                    ButtonVariant::Ghost,
                                                    ControlSize::Xs,
                                                    move || store.export_playlist_txt(&pid_txt_exp),
                                                ))
                                                .child(ui_button(
                                                    "Export JSON",
                                                    ButtonVariant::Ghost,
                                                    ControlSize::Xs,
                                                    move || {
                                                        store.export_playlist_json(&pid_json_exp);
                                                    },
                                                ))
                                                .child(ui_button(
                                                    "Import .txt URLs",
                                                    ButtonVariant::Ghost,
                                                    ControlSize::Xs,
                                                    move || {
                                                        store.import_playlist_txt_from_file(
                                                            &pid_txt_imp,
                                                        );
                                                    },
                                                )),
                                        ),
                                )
                                // Sort strip + Grid/List toggle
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
                                                .gap_1()
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Custom",
                                                    PlaylistSort::Custom,
                                                ))
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Newest",
                                                    PlaylistSort::DateAddedNewest,
                                                ))
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Oldest",
                                                    PlaylistSort::DateAddedOldest,
                                                ))
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Title A-Z",
                                                    PlaylistSort::TitleAsc,
                                                ))
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Title Z-A",
                                                    PlaylistSort::TitleDesc,
                                                ))
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Shortest",
                                                    PlaylistSort::DurationAsc,
                                                ))
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Longest",
                                                    PlaylistSort::DurationDesc,
                                                ))
                                                .child(pl_sort_pill(
                                                    store,
                                                    "Channel",
                                                    PlaylistSort::ChannelAsc,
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
                                                    ControlSize::Xs,
                                                    move || {
                                                        matches!(
                                                            store.playlist_view_layout.get(),
                                                            BrowseLayout::Grid
                                                        )
                                                    },
                                                    palette_fn,
                                                    move || store.current_icon_mode(),
                                                    move || {
                                                        store
                                                            .playlist_view_layout
                                                            .set(BrowseLayout::Grid);
                                                    },
                                                ))
                                                .child(ui_icon_button(
                                                    IconId::ListView,
                                                    "List layout",
                                                    ControlSize::Xs,
                                                    move || {
                                                        matches!(
                                                            store.playlist_view_layout.get(),
                                                            BrowseLayout::List
                                                        )
                                                    },
                                                    palette_fn,
                                                    move || store.current_icon_mode(),
                                                    move || {
                                                        store
                                                            .playlist_view_layout
                                                            .set(BrowseLayout::List);
                                                    },
                                                )),
                                        ),
                                );

                            if entries.is_empty() {
                                detail = detail.child(ui_empty_state(
                                    IconId::Playlists,
                                    if query.is_empty() {
                                        "This playlist has no videos yet"
                                    } else {
                                        "No playlist items match your filter"
                                    },
                                    "Use Quick Bookmark, Add to Playlist on any video card, or promote your Watch Queue.",
                                    palette_fn,
                                ));
                            } else if matches!(
                                store.playlist_view_layout.get(),
                                BrowseLayout::Grid
                            ) {
                                let layout_style = store.ui_layout_style();
                                let distraction =
                                    store.settings.with(|s| s.distraction.clone());
                                let mut grid = view().flex_row().flex_wrap().gap_5();
                                for (_, entry) in entries {
                                    grid = grid.child(render_video_card(
                                        store,
                                        entry.video,
                                        layout_style,
                                        &distraction,
                                    ));
                                }
                                detail = detail.child(grid);
                            } else {
                                let allow_reorder =
                                    matches!(sort, PlaylistSort::Custom) && query.is_empty();
                                for (orig_idx, entry) in entries {
                                    let play_v = entry.video.clone();
                                    let next_v = entry.video.clone();
                                    let pick_v = entry.video.clone();
                                    let pid_up = active_id.clone();
                                    let pid_dn = active_id.clone();
                                    let pid_rm = active_id.clone();
                                    let eid_rm = entry.entry_id.clone();
                                    let watched_ratio =
                                        store.video_watch_progress_ratio(&entry.video.id);
                                    let dur_label = entry
                                        .video
                                        .duration_secs
                                        .map(format_duration)
                                        .unwrap_or_else(|| "LIVE".to_owned());

                                    detail = detail.child(
                                        lib_row_surface(is_modern)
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
                                                        store.open_watch(play_v.clone());
                                                    })
                                                    .child(ui_badge(
                                                        format!("#{}", entry.position + 1),
                                                        BadgeTone::Neutral,
                                                    ))
                                                    .child(is_modern.then(|| {
                                                        lib_row_thumbnail(
                                                            store,
                                                            entry.video.thumbnail_url.clone(),
                                                            dur_label.clone(),
                                                            blur_thumbs,
                                                        )
                                                    }))
                                                    .child(
                                                        view()
                                                            .flex_1()
                                                            .gap_1()
                                                            .child(
                                                                text(entry.video.title)
                                                                    .text_sm()
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(move || {
                                                                        theme().card_foreground
                                                                    }),
                                                            )
                                                            .child(
                                                                text(entry.video.channel_name)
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
                                                    .gap_1()
                                                    .child(watched_ratio.map(|r| {
                                                        ui_badge(
                                                            format!("{}%", (r * 100.0).round() as u32),
                                                            BadgeTone::Success,
                                                        )
                                                    }))
                                                    .child((!is_modern).then(|| {
                                                        ui_badge(dur_label, BadgeTone::Neutral)
                                                    }))
                                                    .child(ui_button(
                                                        "Play Next",
                                                        ButtonVariant::Ghost,
                                                        ControlSize::Xs,
                                                        move || {
                                                            store.play_next_insert(next_v.clone());
                                                        },
                                                    ))
                                                    .child(ui_button(
                                                        "+ Playlist",
                                                        ButtonVariant::Ghost,
                                                        ControlSize::Xs,
                                                        move || {
                                                            store.open_playlist_picker(
                                                                pick_v.clone(),
                                                            );
                                                        },
                                                    ))
                                                    .child(allow_reorder.then(|| {
                                                        view()
                                                            .flex_row()
                                                            .gap_1()
                                                            .child(ui_button(
                                                                "Up",
                                                                ButtonVariant::Ghost,
                                                                ControlSize::Xs,
                                                                move || {
                                                                    store.move_playlist_item(
                                                                        &pid_up, orig_idx, true,
                                                                    );
                                                                },
                                                            ))
                                                            .child(ui_button(
                                                                "Down",
                                                                ButtonVariant::Ghost,
                                                                ControlSize::Xs,
                                                                move || {
                                                                    store.move_playlist_item(
                                                                        &pid_dn, orig_idx, false,
                                                                    );
                                                                },
                                                            ))
                                                    }))
                                                    .child(ui_button(
                                                        "Remove",
                                                        ButtonVariant::Outline,
                                                        ControlSize::Xs,
                                                        move || {
                                                            store.remove_playlist_item(
                                                                &pid_rm, &eid_rm,
                                                            );
                                                        },
                                                    )),
                                            ),
                                    );
                                }
                            }
                            detail.into_element()
                        })),
                    ),
            ),
    )
}

/// Renders the Remote Public Playlist viewer (`AppRoute::RemotePlaylist(PlaylistId)`) with
/// metadata, `Play All`, `Queue All`, and `Save as Local Playlist`.
pub(crate) fn remote_playlist_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();

    scroll()
        .flex_1()
        .child(view().px_5().pt_2().pb_5().gap_3().child(dynamic(move || {
            let layout_style = store.ui_layout_style();
            let is_modern = layout_style == UiLayoutStyle::CinemaModern;
            let distraction = store.settings.with(|s| s.distraction.clone());
            let blur_thumbs = distraction.blur_thumbnails;
            let loading = store.remote_playlist_loading.get();
            let loading_more = store.remote_playlist_loading_more.get();
            let has_more = store.remote_playlist_continuation.with(Option::is_some);
            let pl_layout = store.playlist_view_layout.get();
            let summary = store.remote_playlist_summary.get();
            let entries = store.remote_playlist_entries.get();

            if loading && summary.is_none() && entries.is_empty() {
                return ui_empty_state(
                    IconId::Refresh,
                    "Loading remote playlist...",
                    "Fetching playlist metadata and video entries via pure-Rust extraction...",
                    palette_fn,
                )
                .into_element();
            }

            let title = summary
                .as_ref()
                .map(|s| s.title.clone())
                .unwrap_or_else(|| "Remote Playlist".to_owned());
            let desc = summary
                .as_ref()
                .map(|s| s.description.clone())
                .unwrap_or_default();
            let count = entries.len();
            let remote_stats = store.compute_playlist_duration_stats(&entries);
            let merge_summary = summary.clone();
            let merge_entries = entries.clone();
            let videos_all: Vec<VideoSummary> = entries.iter().map(|e| e.video.clone()).collect();
            let videos_play = videos_all.clone();
            let videos_shuffle = videos_all.clone();
            let videos_queue = videos_all;

            let mut col = view().gap_4().child(
                lib_row_surface(is_modern)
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
                                    .flex_1()
                                    .gap_1()
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                text(title)
                                                    .role(AccessibilityRole::Header)
                                                    .text_lg()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().card_foreground),
                                            )
                                            .child(ui_badge(
                                                if count == 1 {
                                                    "1 video".to_owned()
                                                } else {
                                                    format!("{count} videos")
                                                },
                                                BadgeTone::Primary,
                                            )),
                                    )
                                    .child((!desc.trim().is_empty()).then(|| {
                                        text(desc)
                                            .selectable(true)
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground)
                                    })),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(lib_action_button(store, "Play All", true, move || {
                                        play_video_list(store, &videos_play, false, false);
                                    }))
                                    .child(lib_action_button(store, "Shuffle", false, move || {
                                        play_video_list(store, &videos_shuffle, true, false);
                                    }))
                                    .child(lib_action_button(
                                        store,
                                        "Queue All",
                                        false,
                                        move || {
                                            for v in &videos_queue {
                                                store.enqueue_video(v.clone());
                                            }
                                        },
                                    ))
                                    .child(lib_action_button(
                                        store,
                                        "Save as Local Playlist",
                                        false,
                                        move || store.save_remote_playlist_locally(),
                                    ))
                                    .child(lib_action_button(
                                        store,
                                        "+ Add to Saved Playlist...",
                                        false,
                                        move || {
                                            if let Some(ref s) = merge_summary {
                                                let preloaded =
                                                    (!has_more).then(|| merge_entries.clone());
                                                store.open_merge_remote_playlist_modal(
                                                    s.clone(),
                                                    preloaded,
                                                );
                                            }
                                        },
                                    ))
                                    .child(ui_icon_button(
                                        IconId::Grid,
                                        "Grid layout",
                                        ControlSize::Sm,
                                        move || {
                                            matches!(
                                                store.playlist_view_layout.get(),
                                                BrowseLayout::Grid
                                            )
                                        },
                                        palette_fn,
                                        move || store.current_icon_mode(),
                                        move || store.playlist_view_layout.set(BrowseLayout::Grid),
                                    ))
                                    .child(ui_icon_button(
                                        IconId::ListView,
                                        "List layout",
                                        ControlSize::Sm,
                                        move || {
                                            matches!(
                                                store.playlist_view_layout.get(),
                                                BrowseLayout::List
                                            )
                                        },
                                        palette_fn,
                                        move || store.current_icon_mode(),
                                        move || store.playlist_view_layout.set(BrowseLayout::List),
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
                                    })),
                            ),
                    )
                    .child(render_playlist_duration_bar(store, remote_stats, is_modern)),
            );

            if entries.is_empty() {
                col = col.child(ui_empty_state(
                    IconId::Playlists,
                    "No videos found in this remote playlist",
                    "The playlist may be private, empty, or temporarily unreachable.",
                    palette_fn,
                ));
            } else if matches!(pl_layout, BrowseLayout::Grid) {
                let mut grid = view().flex_row().flex_wrap().gap_5();
                for entry in entries {
                    grid = grid.child(render_video_card(
                        store,
                        entry.video,
                        layout_style,
                        &distraction,
                    ));
                }
                col = col.child(grid);
            } else {
                let mut list = view().gap_2();
                for (idx, entry) in entries.into_iter().enumerate() {
                    let play_v = entry.video.clone();
                    let next_v = entry.video.clone();
                    let pick_v = entry.video.clone();
                    let dur_label = entry
                        .video
                        .duration_secs
                        .map(format_duration)
                        .unwrap_or_else(|| "LIVE".to_owned());

                    list = list.child(
                        lib_row_surface(is_modern)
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
                                    .on_press(move || store.open_watch(play_v.clone()))
                                    .child(ui_badge(format!("#{}", idx + 1), BadgeTone::Primary))
                                    .child(is_modern.then(|| {
                                        lib_row_thumbnail(
                                            store,
                                            entry.video.thumbnail_url.clone(),
                                            dur_label.clone(),
                                            blur_thumbs,
                                        )
                                    }))
                                    .child(
                                        view()
                                            .flex_1()
                                            .gap_1()
                                            .child(
                                                text(entry.video.title)
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().card_foreground),
                                            )
                                            .child(
                                                text(entry.video.channel_name)
                                                    .text_xs()
                                                    .text_color(move || theme().muted_foreground),
                                            ),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        (!is_modern)
                                            .then(|| ui_badge(dur_label, BadgeTone::Neutral)),
                                    )
                                    .child(ui_button(
                                        "Play Next",
                                        ButtonVariant::Ghost,
                                        ControlSize::Xs,
                                        move || store.play_next_insert(next_v.clone()),
                                    ))
                                    .child(ui_button(
                                        "+ Playlist",
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || store.open_playlist_picker(pick_v.clone()),
                                    )),
                            ),
                    );
                }
                col = col.child(list);
            }

            if has_more {
                col = col.child(view().w_full().items_center().py_3().child(if is_modern {
                    ui_soft_pill_button(
                        if loading_more {
                            "Loading more videos..."
                        } else {
                            "Load More Videos"
                        },
                        move || store.load_more_remote_playlist_items(),
                    )
                    .into_element()
                } else {
                    ui_button(
                        if loading_more {
                            "Loading more videos..."
                        } else {
                            "Load More Videos"
                        },
                        ButtonVariant::Secondary,
                        ControlSize::Md,
                        move || store.load_more_remote_playlist_items(),
                    )
                    .into_element()
                }));
            }

            col.into_element()
        })))
}

/// Renders searchable local Watch History with Watch Time Analytics card, Newest/Oldest sort,
/// exact timestamps toggle, Manual Save Progress support, Mark Watched/Unwatched, and single-item delete.
pub(crate) fn history_view(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    let filtered_history = computed(move || {
        let query = store.history_search.get();
        let trimmed = query.trim();
        let case_sens = store.history_case_sensitive.get();
        let sort = store.settings.with(|s| s.library_ui.history_sort);
        let lower_q = if !case_sens && !trimmed.is_empty() {
            trimmed.to_ascii_lowercase()
        } else {
            String::new()
        };
        let mut list: Vec<_> = store
            .history
            .get()
            .into_iter()
            .filter(|entry| {
                if trimmed.is_empty() {
                    return true;
                }
                if case_sens {
                    entry.video.title.contains(trimmed)
                        || entry.video.channel_name.contains(trimmed)
                } else {
                    entry.video.title.to_ascii_lowercase().contains(&lower_q)
                        || entry
                            .video
                            .channel_name
                            .to_ascii_lowercase()
                            .contains(&lower_q)
                }
            })
            .collect();
        match sort {
            HistorySort::MostRecent => {
                list.sort_by_key(|a| std::cmp::Reverse(a.watched_at_unix));
            }
            HistorySort::OldestFirst => {
                list.sort_by_key(|a| a.watched_at_unix);
            }
        }
        list
    });

    scroll().flex_1().child(
        view()
            .px_5()
            .pt_2()
            .pb_5()
            .gap_3()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(ui_section_header(
                        move || store.tr("nav.history"),
                        Some(SharedString::from(
                            "Stored strictly on your device in SQLite WAL. Click any item to resume where you left off.",
                        )),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(ui_button(
                                "Year in Review",
                                ButtonVariant::Primary,
                                ControlSize::Sm,
                                move || store.open_year_recap(),
                            ))
                            .child(
                                ui_input(
                                    store.history_search,
                                    "Search watch history...".to_owned(),
                                    |_| {},
                                )
                                .w(px(220.0)),
                            )
                            .child(lib_filter_pill(
                                store,
                                "Case Sensitive",
                                move || store.history_case_sensitive.get(),
                                move || store.history_case_sensitive.update(|v| *v = !*v),
                            ))
                            .child(lib_filter_pill(
                                store,
                                "Newest",
                                move || {
                                    store.settings.with(|s| {
                                        s.library_ui.history_sort == HistorySort::MostRecent
                                    })
                                },
                                move || {
                                    store.update_settings(|s| {
                                        s.library_ui.history_sort = HistorySort::MostRecent;
                                    });
                                },
                            ))
                            .child(lib_filter_pill(
                                store,
                                "Oldest",
                                move || {
                                    store.settings.with(|s| {
                                        s.library_ui.history_sort == HistorySort::OldestFirst
                                    })
                                },
                                move || {
                                    store.update_settings(|s| {
                                        s.library_ui.history_sort = HistorySort::OldestFirst;
                                    });
                                },
                            ))
                            .child(lib_filter_pill(
                                store,
                                "Exact Timestamps",
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.appearance.show_exact_watch_timestamps)
                                },
                                move || {
                                    store.update_settings(|s| {
                                        s.appearance.show_exact_watch_timestamps =
                                            !s.appearance.show_exact_watch_timestamps;
                                    });
                                },
                            ))
                            .child(ui_button(
                                "Prune > 30d",
                                ButtonVariant::Outline,
                                ControlSize::Sm,
                                move || store.prune_history_older_than_days(30),
                            ))
                            .child(ui_button(
                                "Clear History",
                                ButtonVariant::Danger,
                                ControlSize::Sm,
                                move || store.clear_watch_history(),
                            )),
                    ),
            )
            // Manual Save Progress mode indicator bar
            .child(when(
                move || {
                    store
                        .settings
                        .with(|s| s.watched_progress_mode == WatchedProgressMode::Manual)
                },
                move || {
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .bg(move || theme().secondary)
                        .child(
                            text("Manual Save Progress mode is active. Save the currently playing video timestamp on demand.")
                                .text_xs()
                                .text_color(move || theme().secondary_foreground),
                        )
                        .child(ui_button(
                            "Save Progress Now",
                            ButtonVariant::Primary,
                            ControlSize::Xs,
                            move || store.save_current_watch_progress(),
                        ))
                },
            ))
            // Local Watch Time Analytics Card (WatchHistoryStats)
            .child(dynamic(move || {
                let is_modern = store.ui_layout_style() == UiLayoutStyle::CinemaModern;
                let stats = store.history_stats.get();
                let mut card = lib_row_surface(is_modern)
                    .gap_3()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(icon_svg(IconId::BarChart, palette_fn, "primary", 16.0))
                                    .child(
                                        text("Local Watch Time Analytics")
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().card_foreground),
                                    ),
                            )
                            .child(ui_button(
                                "Refresh Stats",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || store.refresh_history_stats(),
                            )),
                    )
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .gap_3()
                            .child(stat_tile("Total Videos", stats.total_videos.to_string()))
                            .child(stat_tile("Completed", stats.completed_videos.to_string()))
                            .child(stat_tile(
                                "Total Watch Time",
                                format_watch_hours(stats.total_watch_secs),
                            )),
                    );

                if !stats.top_channels.is_empty() {
                    let mut top_row = view().flex_row().flex_wrap().items_center().gap_2().child(
                        text("Top Channels:")
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().muted_foreground),
                    );
                    for ch in stats.top_channels.into_iter().take(5) {
                        let cid = ch.channel_id.clone();
                        let cname = ch.channel_name.clone();
                        let label = format!(
                            "{} ({} | {})",
                            ch.channel_name,
                            ch.videos_watched,
                            format_watch_hours(ch.total_watch_secs)
                        );
                        top_row = top_row.child(ui_button(
                            SharedString::from(label),
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || store.open_channel(cid.clone(), Some(cname.clone())),
                        ));
                    }
                    card = card.child(ui_separator()).child(top_row);
                }

                card
            }))
            // History Entries List
            .child(dynamic(move || {
                let filtered = filtered_history.get();
                let is_modern = store.ui_layout_style() == UiLayoutStyle::CinemaModern;
                let exact_ts = store
                    .settings
                    .with(|s| s.appearance.show_exact_watch_timestamps);
                let blur_thumbs = store
                    .settings
                    .with_untracked(|s| s.distraction.blur_thumbnails);

                if filtered.is_empty() {
                    return ui_empty_state(
                        IconId::History,
                        "No watch history entries",
                        "Videos you open on the Watch stage appear here when history recording is enabled.",
                        palette_fn,
                    )
                    .into_element();
                }

                let mut col = view().gap_2();
                for entry in filtered {
                    let vid = entry.video.id.clone();
                    let vid_del = vid.clone();
                    let v_toggle = entry.video.clone();
                    let v_pick = entry.video.clone();
                    let resume = entry.progress_secs;
                    let title = entry.video.title.clone();
                    let ts_label = format_unix_timestamp(entry.watched_at_unix, exact_ts);
                    let dur_label = entry
                        .video
                        .duration_secs
                        .map(format_duration)
                        .unwrap_or_else(|| "LIVE".to_owned());
                    let pct = entry
                        .video
                        .duration_secs
                        .filter(|&d| d > 0)
                        .map(|d| ((resume as f32 / d as f32) * 100.0).clamp(0.0, 100.0))
                        .unwrap_or(0.0);

                    col = col.child(
                        lib_row_surface(is_modern)
                            .gap_2()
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
                                                store.open_watch_by_id(
                                                    vid.clone(),
                                                    Some(title.clone()),
                                                    resume,
                                                );
                                            })
                                            .child(is_modern.then(|| {
                                                lib_row_thumbnail(
                                                    store,
                                                    entry.video.thumbnail_url.clone(),
                                                    dur_label,
                                                    blur_thumbs,
                                                )
                                            }))
                                            .child(
                                                view()
                                                    .flex_1()
                                                    .gap_1()
                                                    .child(
                                                        text(entry.video.title)
                                                            .text_sm()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(move || {
                                                                theme().card_foreground
                                                            }),
                                                    )
                                                    .child(
                                                        view()
                                                            .flex_row()
                                                            .flex_wrap()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                text(entry.video.channel_name)
                                                                    .text_xs()
                                                                    .text_color(move || {
                                                                        theme().muted_foreground
                                                                    }),
                                                            )
                                                            .child(
                                                                text(ts_label)
                                                                    .text_xs()
                                                                    .tabular_nums()
                                                                    .text_color(move || {
                                                                        theme().muted_foreground
                                                                    }),
                                                            ),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .child(if is_modern {
                                                ui_timestamp_pill(format!(
                                                    "Resume {}",
                                                    format_duration(resume)
                                                ))
                                                .into_element()
                                            } else {
                                                ui_badge(
                                                    format!("Resume {}", format_duration(resume)),
                                                    BadgeTone::Primary,
                                                )
                                                .into_element()
                                            })
                                            .child(ui_button(
                                                "+ Playlist",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || {
                                                    store.open_playlist_picker(v_pick.clone());
                                                },
                                            ))
                                            .child(ui_button(
                                                "Mark Unwatched",
                                                ButtonVariant::Outline,
                                                ControlSize::Xs,
                                                move || store.toggle_video_watched(&v_toggle),
                                            ))
                                            .child(ui_button(
                                                "Delete",
                                                ButtonVariant::Ghost,
                                                ControlSize::Xs,
                                                move || store.delete_history_entry(&vid_del),
                                            )),
                                    ),
                            )
                            .child((pct > 0.5).then(move || {
                                ui_progress_bar(move || pct, "Watched progress")
                            })),
                    );
                }
                col.into_element()
            })),
    )
}

/// Renders the Real Offline Downloads Queue and Offline Library (`offline_only` filters to
/// completed items) with live speed (`MB/s`), ETA, Pause/Resume/Cancel/Retry/Delete,
/// Open Folder, and direct `Play Offline` launching into native `libmpv`.
pub(crate) fn downloads_view(store: AppStore, offline_only: bool) -> impl IntoElement {
    let palette_fn = move || store.current_palette();

    scroll().flex_1().child(
        view()
            .px_5()
            .pt_2()
            .pb_5()
            .gap_3()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(ui_section_header(
                        if offline_only {
                            "Offline Library"
                        } else {
                            "Downloads"
                        },
                        Some(SharedString::from(
                            "Resumable offline MP4, MKV, Opus audio, and caption archives played directly in native libmpv.",
                        )),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(lib_action_button(store, "Open Folder", false, move || {
                                store.open_downloads_folder();
                            }))
                            .child(ui_button(
                                "Download Settings",
                                ButtonVariant::Outline,
                                ControlSize::Sm,
                                move || store.open_settings(SettingsCategory::Player),
                            )),
                    ),
            )
            .child(dynamic(move || {
                let is_modern = store.ui_layout_style() == UiLayoutStyle::CinemaModern;
                let telemetry_map = store.download_telemetry.get();
                let jobs: Vec<_> = store
                    .downloads
                    .get()
                    .into_iter()
                    .filter(|j| !offline_only || matches!(j.status, DownloadStatus::Completed))
                    .collect();

                if jobs.is_empty() {
                    return ui_empty_state(
                        if offline_only {
                            IconId::Offline
                        } else {
                            IconId::Downloads
                        },
                        if offline_only {
                            "No completed offline files yet"
                        } else {
                            "Download queue is empty"
                        },
                        "Use Download Video or Download Audio on any Watch page to save streams offline.",
                        palette_fn,
                    )
                    .into_element();
                }

                let mut col = view().gap_2();
                for job in jobs {
                    let did_pause = job.id.clone();
                    let did_cancel = job.id.clone();
                    let did_retry = job.id.clone();
                    let did_del_rec = job.id.clone();
                    let did_del_file = job.id.clone();
                    let job_play = job.clone();

                    let pct = job
                        .total_bytes
                        .filter(|&t| t > 0)
                        .map(|t| {
                            ((job.bytes_downloaded as f32 / t as f32) * 100.0).clamp(0.0, 100.0)
                        })
                        .unwrap_or(match job.status {
                            DownloadStatus::Completed => 100.0,
                            DownloadStatus::Muxing => 92.0,
                            DownloadStatus::Downloading => 15.0,
                            _ => 0.0,
                        });
                    let tone = match job.status {
                        DownloadStatus::Completed => BadgeTone::Success,
                        DownloadStatus::Failed | DownloadStatus::Cancelled => BadgeTone::Danger,
                        DownloadStatus::Paused => BadgeTone::Warning,
                        _ => BadgeTone::Primary,
                    };

                    let live_tel = telemetry_map.get(job.id.as_str()).copied();
                    let transfer_line = {
                        let mut parts = Vec::new();
                        match job.total_bytes {
                            Some(total) if total > 0 => parts.push(format!(
                                "{} / {} ({:.0}%)",
                                format_bytes(job.bytes_downloaded),
                                format_bytes(total),
                                pct
                            )),
                            _ if job.bytes_downloaded > 0 => {
                                parts.push(format_bytes(job.bytes_downloaded));
                            }
                            _ => {}
                        }
                        if let Some(tel) = live_tel {
                            if tel.bytes_per_sec > 0 {
                                parts.push(format_speed(tel.bytes_per_sec));
                            }
                            if let Some(eta) = tel.eta_secs {
                                parts.push(format!("ETA {}", format_duration(eta)));
                            }
                        }
                        if let Some(ref out) = job.output_path {
                            parts.push(out.clone());
                        }
                        parts.join(" | ")
                    };

                    let status = job.status;
                    let controls = match status {
                        DownloadStatus::Completed => view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(ui_button(
                                "Play Offline",
                                ButtonVariant::Primary,
                                ControlSize::Xs,
                                move || store.play_offline_download(&job_play),
                            ))
                            .child(ui_button(
                                "Open Folder",
                                ButtonVariant::Secondary,
                                ControlSize::Xs,
                                move || store.open_downloads_folder(),
                            ))
                            .child(ui_button(
                                "Delete Record",
                                ButtonVariant::Outline,
                                ControlSize::Xs,
                                move || store.delete_download(&did_del_rec, false),
                            ))
                            .child(ui_button(
                                "Delete File",
                                ButtonVariant::Danger,
                                ControlSize::Xs,
                                move || store.delete_download(&did_del_file, true),
                            ))
                            .into_element(),
                        DownloadStatus::Failed | DownloadStatus::Cancelled => view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(ui_button(
                                "Retry",
                                ButtonVariant::Primary,
                                ControlSize::Xs,
                                move || store.retry_download(&did_retry),
                            ))
                            .child(ui_button(
                                "Delete",
                                ButtonVariant::Outline,
                                ControlSize::Xs,
                                move || store.delete_download(&did_del_rec, false),
                            ))
                            .into_element(),
                        DownloadStatus::Paused => view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(ui_button(
                                "Resume",
                                ButtonVariant::Primary,
                                ControlSize::Xs,
                                move || store.toggle_download_pause(&did_pause),
                            ))
                            .child(ui_button(
                                "Cancel",
                                ButtonVariant::Outline,
                                ControlSize::Xs,
                                move || store.cancel_download(&did_cancel),
                            ))
                            .into_element(),
                        DownloadStatus::Queued
                        | DownloadStatus::Downloading
                        | DownloadStatus::Muxing => view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(ui_button(
                                "Pause",
                                ButtonVariant::Outline,
                                ControlSize::Xs,
                                move || store.toggle_download_pause(&did_pause),
                            ))
                            .child(ui_button(
                                "Cancel",
                                ButtonVariant::Danger,
                                ControlSize::Xs,
                                move || store.cancel_download(&did_cancel),
                            ))
                            .into_element(),
                    };

                    col = col.child(
                        lib_row_surface(is_modern)
                            .gap_2()
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        view()
                                            .flex_1()
                                            .gap_1()
                                            .child(
                                                text(job.title)
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().card_foreground),
                                            )
                                            .child((!transfer_line.is_empty()).then(|| {
                                                text(transfer_line)
                                                    .text_xs()
                                                    .tabular_nums()
                                                    .text_color(move || theme().muted_foreground)
                                            })),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .child(ui_badge(
                                                format!("{:?} / {:?}", job.kind, job.quality),
                                                BadgeTone::Neutral,
                                            ))
                                            .child(ui_badge(format!("{:?}", job.status), tone))
                                            .child(controls),
                                    ),
                            )
                            .child(job.error_message.map(|err| {
                                text(format!("Error: {err}"))
                                    .text_xs()
                                    .text_color(move || theme().destructive)
                            }))
                            .child(ui_progress_bar(move || pct, "Download progress")),
                    );
                }
                col.into_element()
            })),
    )
}

fn render_playlist_duration_bar(
    store: AppStore,
    stats: PlaylistDurationStats,
    is_modern: bool,
) -> impl IntoElement {
    let speeds: [(&str, f32); 5] = [
        ("1.0x", 1.0),
        ("1.25x", 1.25),
        ("1.5x", 1.5),
        ("1.75x", 1.75),
        ("2.0x", 2.0),
    ];

    let total_text = if stats.known_count == 0 {
        "Total time: N/A".to_owned()
    } else {
        format!("Total: {}", format_playlist_total_time(stats.total_secs))
    };
    let remaining_text = if stats.known_count == 0 {
        None
    } else if stats.remaining_secs == 0 && stats.total_secs > 0 {
        Some("Completed".to_owned())
    } else if stats.watched_secs > 0 {
        Some(format!(
            "Remaining: {}",
            format_playlist_total_time(stats.remaining_secs)
        ))
    } else {
        None
    };
    let untimed_note = (stats.known_count < stats.total_count && stats.total_count > 0)
        .then(|| format!("({}/{} timed)", stats.known_count, stats.total_count));

    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_lg()
        .when(!is_modern, |v| {
            v.border_1().border_color(move || theme().border)
        })
        .bg(move || theme().background)
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(ui_badge(total_text, BadgeTone::Primary))
                .child(remaining_text.map(|r| {
                    ui_badge(
                        r,
                        if stats.remaining_secs == 0 {
                            BadgeTone::Success
                        } else {
                            BadgeTone::Neutral
                        },
                    )
                }))
                .child(dynamic(move || {
                    let speed = store.playlist_duration_speed.get();
                    (stats.known_count > 0 && (speed - 1.0).abs() > 0.01).then(|| {
                        let base_secs = if stats.watched_secs > 0 {
                            PlaylistDurationStats::time_at_speed(stats.remaining_secs, speed)
                        } else {
                            PlaylistDurationStats::time_at_speed(stats.total_secs, speed)
                        };
                        let prefix = if stats.watched_secs > 0 {
                            "Left"
                        } else {
                            "Finish"
                        };
                        ui_badge(
                            format!(
                                "{prefix} at {speed:.2}x: {}",
                                format_playlist_total_time(base_secs)
                            ),
                            BadgeTone::Success,
                        )
                    })
                }))
                .child(untimed_note.map(|n| {
                    text(n)
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground)
                })),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    text("Speed:")
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .children(speeds.into_iter().map(move |(label, mult)| {
                    lib_filter_pill(
                        store,
                        label,
                        move || (store.playlist_duration_speed.get() - mult).abs() < 0.01,
                        move || store.playlist_duration_speed.set(mult),
                    )
                })),
        )
}

fn lib_row_surface(is_modern: bool) -> View {
    if is_modern {
        view().rounded_xl().bg(move || theme().card).p_3()
    } else {
        ui_surface()
    }
}

fn lib_row_thumbnail(
    store: AppStore,
    thumb_url: Option<String>,
    duration_label: String,
    blur_thumbs: bool,
) -> impl IntoElement {
    view()
        .w(move || Length::from(px((112.0 * store.grid_scale_factor()).clamp(76.0, 224.0))))
        .h(move || {
            Length::from(px(((112.0 * store.grid_scale_factor()).clamp(76.0, 224.0)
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
                        .unwrap_or_else(|| AdaptiveColor::from(black()))
                        .opacity(0.88)
                })
                .child(
                    text(duration_label)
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
}

fn lib_action_button(
    store: AppStore,
    label: &'static str,
    primary: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let cb = std::rc::Rc::new(on_press);
    let is_modern = computed(move || store.ui_layout_style() == UiLayoutStyle::CinemaModern);
    dynamic(move || {
        let cb_call = std::rc::Rc::clone(&cb);
        if is_modern.get() {
            if primary {
                ui_solid_pill_button(label, true, move || cb_call()).into_element()
            } else {
                ui_soft_pill_button(label, move || cb_call()).into_element()
            }
        } else {
            ui_button(
                label,
                if primary {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Secondary
                },
                ControlSize::Sm,
                move || cb_call(),
            )
            .into_element()
        }
    })
}

fn lib_filter_pill(
    store: AppStore,
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .selected(selected)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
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
            text(label)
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

fn play_video_list(store: AppStore, videos: &[VideoSummary], shuffle: bool, reverse: bool) {
    if videos.is_empty() {
        return;
    }
    let mut ordered = videos.to_vec();
    if reverse {
        ordered.reverse();
    }
    store.clear_queue();
    for v in &ordered {
        store.enqueue_video(v.clone());
    }
    store.set_queue_shuffle(shuffle);
    if let Some(first) = store.watch_queue.with_untracked(|q| q.first().cloned()) {
        store.open_watch(first);
    }
}

fn stat_tile(label: &'static str, value: String) -> impl IntoElement {
    view()
        .min_w(px(140.0))
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().background)
        .gap_1()
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(
            text(value)
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
}

fn format_watch_hours(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else if mins > 0 {
        format!("{mins}m")
    } else if total_secs > 0 {
        format!("{total_secs}s")
    } else {
        "0m".to_owned()
    }
}

fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1_073_741_824.0;
    const MIB: f64 = 1_048_576.0;
    const KIB: f64 = 1_024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_speed(bytes_per_sec: u64) -> String {
    format!("{}/s", format_bytes(bytes_per_sec))
}

fn format_unix_timestamp(ts: i64, exact: bool) -> String {
    if ts <= 0 {
        return "Unknown time".to_owned();
    }
    if !exact {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(ts);
        let diff = now.saturating_sub(ts).max(0);
        if diff < 60 {
            return "Just now".to_owned();
        }
        if diff < 3_600 {
            return format!("{}m ago", diff / 60);
        }
        if diff < 86_400 {
            return format!("{}h ago", diff / 3_600);
        }
        return format!("{}d ago", diff / 86_400);
    }
    // Pure-Rust civil date conversion from Unix epoch seconds (UTC).
    let days = ts.div_euclid(86_400);
    let secs_of_day = ts.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02} UTC")
}

fn pl_sort_pill(store: AppStore, label: &'static str, sort: PlaylistSort) -> impl IntoElement {
    lib_filter_pill(
        store,
        label,
        move || store.playlist_sort.get() == sort,
        move || store.playlist_sort.set(sort),
    )
}
