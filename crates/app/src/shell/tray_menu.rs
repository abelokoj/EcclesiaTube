//! Reactive OS System Tray (`set_tray`), Application Menu (`set_application_menu`),
//! full `ShortcutRegistry` + Vim Keymap keyboard dispatcher (`on_key`), OS MediaSession hooks,
//! and live OS `ecclesiatube://` deep-link / second-instance listeners.

use ecclesia_tube_core::{PlaybackState, ShortcutAction, ShortcutPreset};
use nsh_core::desktop::MenuRole;
use nsh_core::element::ImageSrc;
use nsh_core::element::desktop::{MenuItem, quit, set_application_menu, set_tray, tray};
use nsh_core::keymap::When;
use nsh_core::media_session::MediaSessionAction;
use nsh_core::prelude::*;

use crate::app_icon::preview_data_uri;
use crate::state::{AppRoute, AppStore, SettingsCategory};

/// Registers reactive OS System Tray, Application Menu, global desktop keyboard shortcuts,
/// OS MediaSession controls, and deep-link / second-instance handlers.
pub(crate) fn bind_desktop_integrations(store: AppStore) {
    // Reactive System Tray following ONLY actual app icon or play/pause state transitions
    // (memoized via `computed` so playback ticks and slider drags never rebuild the OS tray).
    let tray_icon_memo = computed(move || store.settings.with(|s| s.appearance.app_icon));
    let tray_playing_memo = computed(move || {
        store
            .playback
            .with(|p| matches!(p.state, PlaybackState::Playing))
    });
    effect(move || {
        let active_icon = tray_icon_memo.get();
        let playing = tray_playing_memo.get();
        let play_label = if playing { "Pause" } else { "Play" };

        set_tray(
            tray()
                .icon(ImageSrc::from(SharedString::from(preview_data_uri(
                    active_icon,
                ))))
                .tooltip("Ecclesia Tube")
                .menu([
                    MenuItem::new("Show Ecclesia Tube")
                        .on_select(move || store.focus_main_window()),
                    MenuItem::separator(),
                    MenuItem::new(play_label).on_select(move || store.toggle_play_pause()),
                    MenuItem::new("Next Video").on_select(move || store.play_next_in_queue()),
                    MenuItem::new("Toggle Mini-Player")
                        .on_select(move || store.toggle_mini_player()),
                    MenuItem::new("Toggle Floating PiP")
                        .on_select(move || store.pip_window_open.update(|v| *v = !*v)),
                    MenuItem::separator(),
                    MenuItem::new("Command Palette")
                        .shortcut("mod+k")
                        .on_select(move || store.command_palette_open.set(true)),
                    MenuItem::new("Settings")
                        .shortcut("mod+,")
                        .on_select(move || store.open_settings(SettingsCategory::Appearance)),
                    MenuItem::separator(),
                    MenuItem::new("Quit Ecclesia Tube").on_select(quit),
                ]),
        );
    });

    // Application Menu (macOS menu bar + Windows/Linux menu roles and global shortcuts).
    effect(move || {
        let focus_on = store.focus_mode.get();
        set_application_menu(vec![
            MenuItem::submenu(
                "File",
                [
                    MenuItem::new("New Tab")
                        .shortcut("mod+t")
                        .on_select(move || store.open_tab(AppRoute::Subscriptions, None, true)),
                    MenuItem::new("New Window")
                        .shortcut("mod+n")
                        .on_select(move || store.spawn_new_window()),
                    MenuItem::new("Close Tab")
                        .shortcut("mod+w")
                        .on_select(move || {
                            let id = store.active_tab_id.get_untracked();
                            store.close_tab(&id);
                        }),
                    MenuItem::new("Reopen Closed Tab")
                        .shortcut("mod+shift+t")
                        .on_select(move || store.reopen_closed_tab()),
                    MenuItem::separator(),
                    MenuItem::new("Settings")
                        .shortcut("mod+,")
                        .on_select(move || store.open_settings(SettingsCategory::Appearance)),
                    MenuItem::separator(),
                    MenuItem::role(MenuRole::Quit),
                ],
            ),
            MenuItem::submenu(
                "View",
                [
                    MenuItem::new("Command Palette")
                        .shortcut("mod+k")
                        .on_select(move || store.command_palette_open.set(true)),
                    MenuItem::new("Keyboard Shortcuts")
                        .shortcut("shift+/")
                        .shortcut_when(When::NotEditing)
                        .on_select(move || store.shortcuts_modal_open.update(|v| *v = !*v)),
                    MenuItem::new("Toggle Sidebar")
                        .shortcut("mod+b")
                        .on_select(move || store.cycle_sidebar_mode()),
                    MenuItem::new("Focus Mode")
                        .shortcut("mod+shift+f")
                        .checked(focus_on)
                        .on_select(move || store.toggle_focus_mode()),
                    MenuItem::separator(),
                    MenuItem::new("Zoom In")
                        .shortcut("mod+=")
                        .on_select(move || store.dispatch_shortcut_action(ShortcutAction::ZoomIn)),
                    MenuItem::new("Zoom Out")
                        .shortcut("mod+-")
                        .on_select(move || store.dispatch_shortcut_action(ShortcutAction::ZoomOut)),
                    MenuItem::new("Reset Zoom")
                        .shortcut("mod+0")
                        .on_select(move || {
                            store.dispatch_shortcut_action(ShortcutAction::ZoomReset);
                        }),
                ],
            ),
            MenuItem::submenu(
                "Playback",
                [
                    MenuItem::new("Play / Pause").on_select(move || store.toggle_play_pause()),
                    MenuItem::new("Next Video").on_select(move || store.play_next_in_queue()),
                    MenuItem::new("Previous Video").on_select(move || store.play_previous_video()),
                    MenuItem::new("Toggle Mute").on_select(move || store.toggle_mute()),
                    MenuItem::new("Toggle Fullscreen")
                        .shortcut("f")
                        .shortcut_when(When::NotEditing)
                        .on_select(move || store.toggle_fullscreen()),
                    MenuItem::new("Docked Mini-Player")
                        .shortcut("mod+p")
                        .on_select(move || store.toggle_mini_player()),
                    MenuItem::new("Floating 16:9 PiP")
                        .on_select(move || store.pip_window_open.update(|v| *v = !*v)),
                ],
            ),
        ]);
    });

    // Global chord bindings (active even inside inputs where appropriate).
    on_key("mod+k", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::OpenCommandPalette);
    });
    on_key("mod+,", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::OpenSettings);
    });
    on_key("mod+t", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::NewTab);
    });
    on_key("mod+n", move |_| store.spawn_new_window());
    on_key("mod+w", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::CloseTab);
    });
    on_key("mod+shift+t", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ReopenClosedTab);
    });
    on_key("ctrl+tab", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::NextTab);
    });
    on_key("ctrl+shift+tab", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::PrevTab);
    });
    on_key("mod+b", move |_| store.cycle_sidebar_mode());
    on_key("mod+shift+f", move |_| store.toggle_focus_mode());
    on_key("mod+p", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleMiniPlayer);
    });
    on_key("mod+l", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::FocusSearch);
    });
    on_key("mod+shift+h", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::OpenHistory);
    });
    if !apple_keys() {
        on_key("ctrl+h", move |_| {
            store.dispatch_shortcut_action(ShortcutAction::OpenHistory);
        });
    }
    on_key("mod+=", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ZoomIn);
    });
    on_key("mod+shift+=", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ZoomIn);
    });
    on_key("mod+-", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ZoomOut);
    });
    on_key("mod+0", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ZoomReset);
    });
    on_key("alt+left", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::NavigateBack);
    });
    on_key("alt+right", move |_| {
        store.dispatch_shortcut_action(ShortcutAction::NavigateForward);
    });

    // Context-aware bindings outside text inputs (`When::NotEditing`), honoring `ShortcutRegistry`
    // and Vim Keymap preset (`h`/`j`/`k`/`l`, `/`, `g`, `G`).
    let watch_opts = KeyOptions {
        when: When::NotEditing,
        repeat: false,
        ..Default::default()
    };
    let repeat_opts = KeyOptions {
        when: When::NotEditing,
        repeat: true,
        ..Default::default()
    };

    on_key_with("space", watch_opts, move |_| {
        if matches!(store.current_route(), AppRoute::Watch(_)) {
            store.dispatch_shortcut_action(ShortcutAction::PlayPause);
        }
    });
    on_key_with("k", watch_opts, move |_| {
        let vim = store
            .settings
            .with_untracked(|s| s.shortcuts.preset == ShortcutPreset::VimNavigation);
        if vim && !matches!(store.current_route(), AppRoute::Watch(_)) {
            store.dispatch_shortcut_action(ShortcutAction::ListMoveUp);
        } else {
            store.dispatch_shortcut_action(ShortcutAction::PlayPauseAlt);
        }
    });
    on_key_with("j", watch_opts, move |_| {
        let vim = store
            .settings
            .with_untracked(|s| s.shortcuts.preset == ShortcutPreset::VimNavigation);
        if vim && !matches!(store.current_route(), AppRoute::Watch(_)) {
            store.dispatch_shortcut_action(ShortcutAction::ListMoveDown);
        } else {
            store.dispatch_shortcut_action(ShortcutAction::SeekBackwardLong);
        }
    });
    on_key_with("l", watch_opts, move |_| {
        let vim = store
            .settings
            .with_untracked(|s| s.shortcuts.preset == ShortcutPreset::VimNavigation);
        if vim && !matches!(store.current_route(), AppRoute::Watch(_)) {
            store.dispatch_shortcut_action(ShortcutAction::NavigateForward);
        } else {
            store.dispatch_shortcut_action(ShortcutAction::SeekForwardLong);
        }
    });
    on_key_with("h", watch_opts, move |_| {
        let vim = store
            .settings
            .with_untracked(|s| s.shortcuts.preset == ShortcutPreset::VimNavigation);
        if vim {
            store.dispatch_shortcut_action(ShortcutAction::NavigateBack);
        }
    });
    on_key_with("/", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::FocusSearch);
    });
    on_key_with("shift+/", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ShowShortcutsHelp);
    });
    on_key_with("left", repeat_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SeekBackward);
    });
    on_key_with("right", repeat_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SeekForward);
    });
    on_key_with("up", repeat_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::VolumeUp);
    });
    on_key_with("down", repeat_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::VolumeDown);
    });
    on_key_with("home", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SeekStart);
    });
    on_key_with("end", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SeekEnd);
    });
    for (digit, action) in [
        ("0", ShortcutAction::SeekStart),
        ("1", ShortcutAction::SeekPercent10),
        ("2", ShortcutAction::SeekPercent20),
        ("3", ShortcutAction::SeekPercent30),
        ("4", ShortcutAction::SeekPercent40),
        ("5", ShortcutAction::SeekPercent50),
        ("6", ShortcutAction::SeekPercent60),
        ("7", ShortcutAction::SeekPercent70),
        ("8", ShortcutAction::SeekPercent80),
        ("9", ShortcutAction::SeekPercent90),
    ] {
        on_key_with(digit, watch_opts, move |_| {
            store.dispatch_shortcut_action(action);
        });
    }
    on_key_with(",", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::PrevFrame);
    });
    on_key_with(".", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::NextFrame);
    });
    on_key_with("d", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SpeedDown);
    });
    on_key_with("u", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SpeedUp);
    });
    on_key_with("[", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SpeedDown);
    });
    on_key_with("]", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SpeedUp);
    });
    on_key_with("m", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleMute);
    });
    on_key_with("c", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleCaptions);
    });
    on_key_with("t", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleTheatre);
    });
    on_key_with("f", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleFullscreen);
    });
    on_key_with("r", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::RefreshFeed);
    });
    on_key_with("shift+n", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::NextVideo);
    });
    on_key_with("shift+p", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::PrevVideo);
    });
    on_key_with("shift+a", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SetAbLoopStart);
    });
    on_key_with("shift+b", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SetAbLoopEnd);
    });

    // Player Enhancement Suite shortcuts (#63)
    on_key_with("alt+c", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleCinemaDimming);
    });
    on_key_with("alt+b", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleVolumeBoost);
    });
    on_key_with("alt+v", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleVideoFilters);
    });
    on_key_with("shift+l", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ToggleLoopVideo);
    });
    on_key_with("alt+f", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::FlipVideoHorizontal);
    });
    on_key_with("alt+r", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::RotateVideo90);
    });
    on_key_with("alt+.", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SpeedIncrementFine);
    });
    on_key_with("alt+,", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::SpeedDecrementFine);
    });
    on_key_with("alt+s", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::CaptureScreenshot);
    });
    on_key_with("escape", watch_opts, move |_| {
        store.dispatch_shortcut_action(ShortcutAction::ExitOverlay);
    });

    // Native OS hardware media keys (Windows SMTC / macOS Now Playing / Linux MPRIS2)
    set_media_action_handler(MediaSessionAction::Play, move || store.set_playing(true));
    set_media_action_handler(MediaSessionAction::Pause, move || store.set_playing(false));
    set_media_action_handler(MediaSessionAction::Stop, move || store.set_playing(false));

    // Live OS deep-link (`ecclesiatube://`) and second-instance CLI forwarder listeners.
    if !store.is_test_mode() {
        drop(spawn(async move {
            loop {
                let url = next_url_scheme_open().await;
                store.handle_incoming_deep_link(&url);
            }
        }));
        drop(spawn(async move {
            loop {
                let launched = next_second_instance().await;
                store.focus_main_window();
                for arg in launched.args {
                    if !arg.starts_with('-') {
                        store.handle_incoming_deep_link(&arg);
                    }
                }
            }
        }));
    }
}
