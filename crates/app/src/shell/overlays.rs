//! Global desktop modal overlays: `Shift+?` Keyboard Shortcuts & Vim reference dialog,
//! multi-playlist Add-to-Playlist picker modal, and optional Startup Workspace Profile chooser.

use ecclesia_tube_core::{ShortcutAction, ShortcutPreset, ShortcutScope};
use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::state::{AppStore, PlaylistMergeSource};
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, ui_badge, ui_button, ui_input, ui_keycap,
    ui_pill_toggle, ui_separator,
};
use crate::ui::icons::{IconId, icon_svg};

/// Renders all global shell modal overlays (Shortcuts cheat-sheet, Add-to-Playlist picker,
/// and Startup Profile chooser).
pub(crate) fn shell_modals(store: AppStore) -> impl IntoElement {
    view()
        .child(shortcuts_cheatsheet_modal(store))
        .child(playlist_picker_modal(store))
        .child(playlist_merge_modal(store))
        .child(startup_profile_picker_modal(store))
}

fn shortcuts_cheatsheet_modal(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    when(
        move || store.shortcuts_modal_open.get(),
        move || {
            overlay().child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.55)
                    })
                    .child(
                        view()
                            .w(px(640.0))
                            .max_h(px(560.0))
                            .rounded_xl()
                            .overflow_hidden()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().popover)
                            .child(
                                view()
                                    .w_full()
                                    .px_4()
                                    .pt_4()
                                    .pb_3()
                                    .gap_3()
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                view()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(icon_svg(
                                                        IconId::Keyboard,
                                                        palette_fn,
                                                        "primary",
                                                        20.0,
                                                    ))
                                                    .child(
                                                        text(move || {
                                                            store.tr(
                                                                "settings.shortcuts_modal_title",
                                                            )
                                                        })
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .truncate()
                                                        .number_of_lines(1u32)
                                                        .text_base()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(move || {
                                                            theme().popover_foreground
                                                        }),
                                                    ),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_2()
                                                    .flex_shrink_0()
                                                    .child(ui_pill_toggle(
                                                        "Standard",
                                                        move || {
                                                            if store.settings.with(|s| {
                                                                s.shortcuts.preset
                                                                    == ShortcutPreset::DefaultDesktop
                                                            }) {
                                                                PillState::Selected
                                                            } else {
                                                                PillState::Inactive
                                                            }
                                                        },
                                                        move || {
                                                            store.set_shortcut_preset(
                                                                ShortcutPreset::DefaultDesktop,
                                                            );
                                                        },
                                                    ))
                                                    .child(ui_pill_toggle(
                                                        "Vim Keymap",
                                                        move || {
                                                            if store.settings.with(|s| {
                                                                s.shortcuts.preset
                                                                    == ShortcutPreset::VimNavigation
                                                            }) {
                                                                PillState::Selected
                                                            } else {
                                                                PillState::Inactive
                                                            }
                                                        },
                                                        move || {
                                                            store.set_shortcut_preset(
                                                                ShortcutPreset::VimNavigation,
                                                            );
                                                        },
                                                    ))
                                                    .child(ui_button(
                                                        "Close (Esc)",
                                                        ButtonVariant::Ghost,
                                                        ControlSize::Xs,
                                                        move || {
                                                            store.shortcuts_modal_open.set(false)
                                                        },
                                                    )),
                                            ),
                                    )
                                    .child(dynamic(move || {
                                        let conflicts = store.shortcut_conflicts.get();
                                        (!conflicts.is_empty()).then(|| {
                                            view()
                                                .px_3()
                                                .py_2()
                                                .rounded_md()
                                                .border_1()
                                                .border_color(move || theme().destructive)
                                                .bg(move || theme().card)
                                                .child(
                                                    text(format!(
                                                        "{} shortcut conflict(s) detected; reset or remap in Settings -> Data & About.",
                                                        conflicts.len()
                                                    ))
                                                    .text_xs()
                                                    .text_color(move || theme().destructive),
                                                )
                                        })
                                    })),
                            )
                            .child(ui_separator())
                            .child(scroll().w_full().flex_1().child(dynamic(move || {
                                let bindings = store.shortcut_bindings();
                                let mut col = view().w_full().pl_4().pr(px(18.0)).py_3().gap_3();
                                for (title, scope) in [
                                    ("Watch Player & Transport", ShortcutScope::Player),
                                    ("Global Navigation & Workspace", ShortcutScope::Global),
                                    ("Browse List & Vim Navigation", ShortcutScope::BrowseList),
                                ] {
                                    let mut section = view().gap_1().child(
                                        text(title)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().muted_foreground),
                                    );
                                    for (action, chord_opt) in bindings
                                        .iter()
                                        .filter(|(a, _)| a.scope() == scope)
                                    {
                                        let chord_text = chord_opt
                                            .map(|c| c.to_string())
                                            .unwrap_or_else(|| "Unbound".to_owned());
                                        section = section.child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .px_2()
                                                .py_1()
                                                .rounded_sm()
                                                .bg(move || theme().card)
                                                .child(
                                                    text(shortcut_action_label(*action))
                                                        .text_xs()
                                                        .text_color(move || {
                                                            theme().card_foreground
                                                        }),
                                                )
                                                .child(ui_keycap(chord_text)),
                                        );
                                    }
                                    col = col.child(section);
                                }
                                col
                            })))
                            .child(ui_separator())
                            .child(
                                view()
                                    .w_full()
                                    .px_4()
                                    .py_3()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        text("Press Shift+? anywhere outside text inputs to toggle this reference.")
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    )
                                    .child(view().flex_shrink_0().child(ui_button(
                                        "Reset Defaults",
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || store.reset_all_shortcuts(),
                                    ))),
                            ),
                    ),
            )
        },
    )
}

fn playlist_picker_modal(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    when(
        move || store.playlist_picker_video.with(Option::is_some),
        move || {
            overlay().child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.55)
                    })
                    .child(
                        view()
                            .w(px(420.0))
                            .max_h(px(480.0))
                            .rounded_xl()
                            .overflow_hidden()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().popover)
                            .child(
                                view()
                                    .w_full()
                                    .px_4()
                                    .pt_4()
                                    .pb_3()
                                    .gap_2()
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                text(move || store.tr("playlist.add_to_picker"))
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .truncate()
                                                    .number_of_lines(1u32)
                                                    .text_base()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().popover_foreground),
                                            )
                                            .child(
                                                button()
                                                    .accessibility_label("Close playlist picker")
                                                    .on_press(move || {
                                                        store.playlist_picker_video.set(None);
                                                    })
                                                    .p_1()
                                                    .rounded_sm()
                                                    .hover(|s| s.bg(move || theme().accent))
                                                    .child(icon_svg(
                                                        IconId::CloseSmall,
                                                        palette_fn,
                                                        "muted-foreground",
                                                        16.0,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        text(move || {
                                            store.playlist_picker_video.with(|v| {
                                                SharedString::from(
                                                    v.as_ref()
                                                        .map(|s| s.title.clone())
                                                        .unwrap_or_default(),
                                                )
                                            })
                                        })
                                        .text_xs()
                                        .number_of_lines(2u32)
                                        .text_color(move || theme().muted_foreground),
                                    ),
                            )
                            .child(ui_separator())
                            .child(scroll().w_full().max_h(px(260.0)).child(dynamic(move || {
                                let Some(video) = store.playlist_picker_video.get() else {
                                    return view();
                                };
                                let entries_map = store.playlist_entries.get();
                                let mut col = view().w_full().pl_4().pr(px(18.0)).py_3().gap_2();
                                for pl in store.playlists.get() {
                                    let pid = pl.id.clone();
                                    let vid = video.clone();
                                    let already_in =
                                        entries_map.get(pl.id.as_str()).is_some_and(|list| {
                                            list.iter().any(|e| e.video.id == vid.id)
                                        });
                                    col = col.child(
                                        button()
                                            .on_press(move || {
                                                store.add_to_playlist(&pid, vid.clone());
                                            })
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(move || theme().border)
                                            .bg(move || theme().card)
                                            .hover(|s| s.bg(move || theme().accent))
                                            .child(
                                                text(pl.title)
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || theme().card_foreground),
                                            )
                                            .child(if already_in {
                                                ui_badge("Saved".to_owned(), BadgeTone::Success)
                                            } else {
                                                ui_badge(
                                                    format!("{} items", pl.item_count),
                                                    BadgeTone::Neutral,
                                                )
                                            }),
                                    );
                                }
                                col
                            })))
                            .child(ui_separator())
                            .child(
                                view()
                                    .w_full()
                                    .px_4()
                                    .py_3()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        ui_input(
                                            store.new_playlist_name,
                                            "Create new playlist...".to_owned(),
                                            move |_| store.create_playlist(),
                                        )
                                        .flex_1(),
                                    )
                                    .child(ui_button(
                                        "Create",
                                        ButtonVariant::Primary,
                                        ControlSize::Sm,
                                        move || store.create_playlist(),
                                    )),
                            ),
                    ),
            )
        },
    )
}

fn playlist_merge_modal(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    when(
        move || store.playlist_merge_source.with(Option::is_some),
        move || {
            overlay().child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.55)
                    })
                    .child(
                        view()
                            .w(px(470.0))
                            .rounded_xl()
                            .overflow_hidden()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().popover)
                            .child(
                                view()
                                    .w_full()
                                    .px_4()
                                    .pt_4()
                                    .pb_3()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        text(move || {
                                            match store.playlist_merge_source.get() {
                                                Some(PlaylistMergeSource::Remote { .. }) => {
                                                    SharedString::from(
                                                        "Save or Combine Playlist",
                                                    )
                                                }
                                                Some(PlaylistMergeSource::IntoTarget {
                                                    target_title,
                                                    ..
                                                }) => SharedString::from(format!(
                                                    "Combine into \"{target_title}\""
                                                )),
                                                None => SharedString::from("Combine Playlist"),
                                            }
                                        })
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .number_of_lines(1u32)
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().popover_foreground),
                                    )
                                    .child(
                                        button()
                                            .accessibility_label("Close combine playlist modal")
                                            .on_press(move || {
                                                store.playlist_merge_source.set(None);
                                            })
                                            .p_1()
                                            .rounded_sm()
                                            .hover(|s| s.bg(move || theme().accent))
                                            .child(icon_svg(
                                                IconId::CloseSmall,
                                                palette_fn,
                                                "muted-foreground",
                                                16.0,
                                            )),
                                    ),
                            )
                            .child(ui_separator())
                            .child(dynamic(move || {
                                let busy = store.playlist_merge_busy.get();
                                match store.playlist_merge_source.get() {
                                    Some(PlaylistMergeSource::Remote { summary, entries }) => {
                                        let save_sum = summary.clone();
                                        let save_entries = entries.clone();
                                        let mut list_col =
                                            view().w_full().pl_4().pr(px(18.0)).py_3().gap_2();
                                        for pl in store.playlists.get() {
                                            let target_id = pl.id.clone();
                                            let s = summary.clone();
                                            let e = entries.clone();
                                            list_col = list_col.child(
                                                button()
                                                    .on_press(move || {
                                                        store.merge_remote_playlist_into(
                                                            s.clone(),
                                                            e.clone(),
                                                            target_id.clone(),
                                                        );
                                                    })
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .w_full()
                                                    .px_3()
                                                    .py_2()
                                                    .rounded_md()
                                                    .border_1()
                                                    .border_color(move || theme().border)
                                                    .bg(move || theme().card)
                                                    .hover(|st| st.bg(move || theme().accent))
                                                    .child(
                                                        text(pl.title)
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(move || {
                                                                theme().card_foreground
                                                            }),
                                                    )
                                                    .child(ui_badge(
                                                        format!("{} items", pl.item_count),
                                                        BadgeTone::Neutral,
                                                    )),
                                            );
                                        }

                                        view()
                                            .w_full()
                                            .child(
                                                view()
                                                    .w_full()
                                                    .px_4()
                                                    .py_3()
                                                    .gap_3()
                                                    .child(
                                                        text(format!(
                                                            "Combine \"{}\" into an existing saved playlist (duplicates skipped automatically) or save it as its own playlist.",
                                                            summary.title
                                                        ))
                                                        .text_xs()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                    )
                                                    .child(ui_button(
                                                        if busy {
                                                            "Saving playlist..."
                                                        } else {
                                                            "Save as New Local Playlist"
                                                        },
                                                        ButtonVariant::Primary,
                                                        ControlSize::Md,
                                                        move || {
                                                            store.save_youtube_playlist_as_local(
                                                                save_sum.clone(),
                                                                save_entries.clone(),
                                                            );
                                                            store.playlist_merge_source.set(None);
                                                        },
                                                    )),
                                            )
                                            .child(ui_separator())
                                            .child(
                                                text("Or merge into an existing saved playlist:")
                                                    .px_4()
                                                    .pt_3()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || theme().muted_foreground),
                                            )
                                            .child(
                                                scroll().w_full().max_h(px(230.0)).child(list_col),
                                            )
                                            .into_element()
                                    }
                                    Some(PlaylistMergeSource::IntoTarget {
                                        target_id,
                                        target_title,
                                    }) => {
                                        let url_target = target_id.clone();
                                        let url_submit_target = target_id.clone();
                                        let mut other_col =
                                            view().w_full().pl_4().pr(px(18.0)).py_3().gap_2();
                                        let mut other_count = 0usize;
                                        for pl in store.playlists.get() {
                                            if pl.id == target_id {
                                                continue;
                                            }
                                            other_count += 1;
                                            let src_id = pl.id.clone();
                                            let dst_id = target_id.clone();
                                            other_col = other_col.child(
                                                button()
                                                    .on_press(move || {
                                                        store.merge_local_playlist_into(
                                                            &src_id, &dst_id,
                                                        );
                                                    })
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .w_full()
                                                    .px_3()
                                                    .py_2()
                                                    .rounded_md()
                                                    .border_1()
                                                    .border_color(move || theme().border)
                                                    .bg(move || theme().card)
                                                    .hover(|st| st.bg(move || theme().accent))
                                                    .child(
                                                        text(pl.title)
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(move || {
                                                                theme().card_foreground
                                                            }),
                                                    )
                                                    .child(ui_badge(
                                                        format!("+ {} items", pl.item_count),
                                                        BadgeTone::Primary,
                                                    )),
                                            );
                                        }

                                        view()
                                            .w_full()
                                            .child(
                                                view()
                                                    .w_full()
                                                    .px_4()
                                                    .py_3()
                                                    .gap_3()
                                                    .child(
                                                        text(format!(
                                                            "Merge another saved playlist or any YouTube playlist URL/ID into \"{target_title}\"."
                                                        ))
                                                        .text_xs()
                                                        .text_color(move || {
                                                            theme().muted_foreground
                                                        }),
                                                    )
                                                    .child(
                                                        text("Add YouTube Playlist by URL or ID:")
                                                            .text_xs()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(move || {
                                                                theme().popover_foreground
                                                            }),
                                                    )
                                                    .child(
                                                        view()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                ui_input(
                                                                    store.playlist_merge_url_draft,
                                                                    "Paste YouTube playlist URL (?list=...) or ID..."
                                                                        .to_owned(),
                                                                    move |raw| {
                                                                        store.merge_youtube_playlist_url_into(
                                                                            raw.to_owned(),
                                                                            url_submit_target.clone(),
                                                                        );
                                                                    },
                                                                )
                                                                .flex_1(),
                                                            )
                                                            .child(ui_button(
                                                                if busy {
                                                                    "Fetching..."
                                                                } else {
                                                                    "Fetch & Combine"
                                                                },
                                                                ButtonVariant::Primary,
                                                                ControlSize::Sm,
                                                                move || {
                                                                    let raw = store
                                                                        .playlist_merge_url_draft
                                                                        .get_untracked();
                                                                    store.merge_youtube_playlist_url_into(
                                                                        raw,
                                                                        url_target.clone(),
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            )
                                            .child(ui_separator())
                                            .child(
                                                text("Or combine another saved playlist:")
                                                    .px_4()
                                                    .pt_3()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || theme().popover_foreground),
                                            )
                                            .child(if other_count == 0 {
                                                text("Create or save another playlist first to merge local playlists.")
                                                    .px_4()
                                                    .py_3()
                                                    .text_xs()
                                                    .text_color(move || theme().muted_foreground)
                                                    .into_element()
                                            } else {
                                                scroll()
                                                    .w_full()
                                                    .max_h(px(210.0))
                                                    .child(other_col)
                                                    .into_element()
                                            })
                                            .into_element()
                                    }
                                    None => view().into_element(),
                                }
                            })),
                    ),
            )
        },
    )
}

fn startup_profile_picker_modal(store: AppStore) -> impl IntoElement {
    when(
        move || store.startup_profile_picker_open.get(),
        move || {
            overlay().child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        theme()
                            .color("hud-scrim")
                            .unwrap_or_else(|| AdaptiveColor::from(black()))
                            .opacity(0.65)
                    })
                    .child(
                        view()
                            .w(px(400.0))
                            .rounded_xl()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().popover)
                            .p_5()
                            .gap_3()
                            .child(
                                text("Choose Workspace Profile")
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().popover_foreground),
                            )
                            .child(
                                text("Select which local profile subscriptions and folders to load for this session.")
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            )
                            .child(dynamic(move || {
                                let mut col = view().gap_2();
                                for prof in store.profiles.get() {
                                    let pid = prof.id.clone();
                                    col = col.child(ui_button(
                                        SharedString::from(prof.name),
                                        ButtonVariant::Secondary,
                                        ControlSize::Md,
                                        move || {
                                            store.switch_profile(pid.clone());
                                            store.startup_profile_picker_open.set(false);
                                        },
                                    ));
                                }
                                col
                            })),
                    ),
            )
        },
    )
}

/// Human-readable label for every [`ShortcutAction`] in cheat-sheets and the Settings remapper.
#[must_use]
pub(crate) const fn shortcut_action_label(action: ShortcutAction) -> &'static str {
    match action {
        ShortcutAction::PlayPause => "Play / Pause",
        ShortcutAction::PlayPauseAlt => "Play / Pause (Alt)",
        ShortcutAction::SeekBackward => "Seek Backward",
        ShortcutAction::SeekForward => "Seek Forward",
        ShortcutAction::SeekBackwardLong => "Seek Backward (2x)",
        ShortcutAction::SeekForwardLong => "Seek Forward (2x)",
        ShortcutAction::PrevChapter => "Previous Chapter",
        ShortcutAction::NextChapter => "Next Chapter",
        ShortcutAction::SpeedDown => "Decrease Speed",
        ShortcutAction::SpeedUp => "Increase Speed",
        ShortcutAction::SpeedReset => "Reset Speed (1.0x)",
        ShortcutAction::VolumeUp => "Volume Up",
        ShortcutAction::VolumeDown => "Volume Down",
        ShortcutAction::ToggleMute => "Toggle Mute",
        ShortcutAction::ToggleCaptions => "Toggle Captions",
        ShortcutAction::CaptionSizeUp => "Increase Caption Size",
        ShortcutAction::CaptionSizeDown => "Decrease Caption Size",
        ShortcutAction::ToggleFullscreen => "Toggle Fullscreen",
        ShortcutAction::ToggleFullWindow => "Toggle Full Window",
        ShortcutAction::ExitOverlay => "Close Overlay / Exit Fullscreen",
        ShortcutAction::ToggleTheatre => "Toggle Theater Mode",
        ShortcutAction::ToggleMiniPlayer => "Toggle Docked Mini-Player",
        ShortcutAction::TogglePip => "Toggle Floating PiP",
        ShortcutAction::SeekStart => "Seek to Start (0%)",
        ShortcutAction::SeekEnd => "Seek to End",
        ShortcutAction::SeekPercent10 => "Seek to 10%",
        ShortcutAction::SeekPercent20 => "Seek to 20%",
        ShortcutAction::SeekPercent30 => "Seek to 30%",
        ShortcutAction::SeekPercent40 => "Seek to 40%",
        ShortcutAction::SeekPercent50 => "Seek to 50%",
        ShortcutAction::SeekPercent60 => "Seek to 60%",
        ShortcutAction::SeekPercent70 => "Seek to 70%",
        ShortcutAction::SeekPercent80 => "Seek to 80%",
        ShortcutAction::SeekPercent90 => "Seek to 90%",
        ShortcutAction::PrevFrame => "Previous Frame (Paused)",
        ShortcutAction::NextFrame => "Next Frame (Paused)",
        ShortcutAction::ToggleStatsForNerds => "Toggle Stats for Nerds",
        ShortcutAction::TakeScreenshot => "Take Screenshot",
        ShortcutAction::NextVideo => "Next Video in Queue",
        ShortcutAction::PrevVideo => "Previous Video",
        ShortcutAction::SetAbLoopStart => "Set A-B Loop Point A",
        ShortcutAction::SetAbLoopEnd => "Set A-B Loop Point B",
        ShortcutAction::ClearAbLoop => "Clear A-B Loop",
        ShortcutAction::ToggleTranscript => "Toggle Transcript Drawer",
        ShortcutAction::SponsorBlockUnskip => "Unskip SponsorBlock Segment",
        ShortcutAction::ToggleCinemaDimming => "Toggle Cinema Dimming",
        ShortcutAction::ToggleVolumeBoost => "Toggle Volume Booster",
        ShortcutAction::ToggleVideoFilters => "Toggle Video Filters",
        ShortcutAction::ToggleLoopVideo => "Toggle Repeat Video",
        ShortcutAction::FlipVideoHorizontal => "Flip Video Horizontally",
        ShortcutAction::RotateVideo90 => "Rotate Video 90 deg",
        ShortcutAction::SpeedIncrementFine => "Fine Speed Up",
        ShortcutAction::SpeedDecrementFine => "Fine Speed Down",
        ShortcutAction::CaptureScreenshot => "Capture Frame Screenshot",
        ShortcutAction::OpenCommandPalette => "Open Command Palette",
        ShortcutAction::FocusSearch => "Focus Search Bar",
        ShortcutAction::ShowShortcutsHelp => "Show Keyboard Shortcuts",
        ShortcutAction::NavigateBack => "Navigate Back",
        ShortcutAction::NavigateForward => "Navigate Forward",
        ShortcutAction::RefreshFeed => "Refresh Subscriptions Feed",
        ShortcutAction::OpenSettings => "Open Settings",
        ShortcutAction::OpenHistory => "Open Watch History",
        ShortcutAction::ToggleQueueDrawer => "Toggle Queue Drawer",
        ShortcutAction::NewTab => "Open New Tab",
        ShortcutAction::CloseTab => "Close Active Tab",
        ShortcutAction::NextTab => "Next Tab",
        ShortcutAction::PrevTab => "Previous Tab",
        ShortcutAction::ReopenClosedTab => "Reopen Closed Tab",
        ShortcutAction::ZoomIn => "Zoom In UI",
        ShortcutAction::ZoomOut => "Zoom Out UI",
        ShortcutAction::ZoomReset => "Reset UI Zoom (100%)",
        ShortcutAction::FindInPage => "Find in Page",
        ShortcutAction::MarkWatched => "Mark Watched",
        ShortcutAction::ListMoveDown => "List Move Down (j)",
        ShortcutAction::ListMoveUp => "List Move Up (k)",
        ShortcutAction::ListOpenSelected => "Open Selected Item",
        ShortcutAction::ListTop => "Jump to Top (gg)",
        ShortcutAction::ListBottom => "Jump to Bottom (G)",
    }
}
