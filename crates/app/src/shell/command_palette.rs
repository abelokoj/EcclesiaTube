//! Centered `560 px` `Ctrl+K` Command Palette (`72 px` top offset, zero dark scrim)
//! built directly over `nsh_base::command()`.

use ecclesia_tube_core::{
    AppIconStyle, AudioEqPreset, IconColorMode, ShortcutPreset, TabBarStyle, ThemeFamily,
    UiLayoutStyle, ViewingMode,
};
use nsh_base::{CommandEntry, CommandItem, button, command, theme};
use nsh_core::prelude::*;

use crate::state::{AppRoute, AppStore, SettingsCategory};
use crate::ui::components::ui_keycap;
use crate::ui::i18n::UiLocale;
use crate::ui::icons::{IconId, icon_svg};

/// Renders the centered `560 px` Command Palette overlay when `command_palette_open` is true.
pub(crate) fn command_palette(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();

    when(
        move || store.command_palette_open.get(),
        move || {
            overlay().child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .pt(px(72.0))
                    // Zero dark backdrop scrim per DESIGN.md; transparent dismiss layer behind card
                    .child(
                        view()
                            .w(px(560.0))
                            .max_h(px(480.0))
                            .rounded_xl()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().popover)
                            .overflow_hidden()
                            .child(
                                command()
                                    .auto_focus(true)
                                    .accessibility_label(move || {
                                        Some(store.tr("palette.cmd.open_palette"))
                                    })
                                    .placeholder(move || Some(store.tr("palette.placeholder")))
                                    .items(move || build_command_items(store))
                                    .on_select(move |id: &SharedString| {
                                        dispatch_command(store, id.as_str());
                                        store.command_palette_open.set(false);
                                    })
                                    .on_cancel(move || store.command_palette_open.set(false))
                                    .search_bar_style(|s| {
                                        s.flex_row()
                                            .items_center()
                                            .gap_2()
                                            .px_3()
                                            .py_2()
                                            .border_b_1()
                                            .border_color(move || theme().border)
                                    })
                                    .search_prefix(icon_svg(
                                        IconId::Search,
                                        palette_fn,
                                        "muted-foreground",
                                        18.0,
                                    ))
                                    .search_suffix(
                                        button()
                                            .accessibility_label("Close command palette")
                                            .on_press(move || {
                                                store.command_palette_open.set(false);
                                            })
                                            .px_2()
                                            .py_1()
                                            .rounded_sm()
                                            .hover(|s| s.bg(move || theme().accent))
                                            .child(
                                                text("Esc")
                                                    .text_xs()
                                                    .text_color(move || theme().muted_foreground),
                                            ),
                                    )
                                    .search_style(|s| {
                                        s.flex_1()
                                            .text_sm()
                                            .text_color(move || theme().popover_foreground)
                                    })
                                    .list_style(|s| s.max_h(px(360.0)).py_2())
                                    .group_style(|s| {
                                        s.px_3()
                                            .py_1()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().muted_foreground)
                                    })
                                    .separator_style(|s| {
                                        s.h(px(1.0)).my_1().bg(move || theme().border)
                                    })
                                    .item_class("focus:bg-accent")
                                    .item_style(|s| {
                                        s.flex_row()
                                            .items_center()
                                            .justify_between()
                                            .w_full()
                                            .pl_3()
                                            .pr(px(18.0))
                                            .py_2()
                                            .rounded(move || theme().radius)
                                            .text_sm()
                                            .text_color(move || theme().popover_foreground)
                                    })
                                    .render_item(move |entry: &CommandEntry| {
                                        let label = entry.label.clone();
                                        let checked = entry.checked;
                                        let shortcut = entry.shortcut_label.clone();
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .w_full()
                                            .gap_2()
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(text(label).text_sm().text_color(
                                                        move || theme().popover_foreground,
                                                    ))
                                                    .child(checked.then(|| {
                                                        text("Active")
                                                            .text_xs()
                                                            .text_color(move || theme().primary)
                                                    })),
                                            )
                                            .child(shortcut.map(ui_keycap))
                                    })
                                    .empty(
                                        view().p_6().items_center().child(
                                            text(move || store.tr("palette.empty"))
                                                .text_sm()
                                                .text_color(move || theme().muted_foreground),
                                        ),
                                    ),
                            ),
                    ),
            )
        },
    )
}

fn build_command_items(store: AppStore) -> Vec<CommandItem> {
    let settings = store.settings.get();
    let active_theme = settings.appearance.theme_family;
    let active_icon = settings.appearance.app_icon;
    let active_tab_style = settings.appearance.tab_bar_style;
    let active_icon_mode = settings.appearance.icon_color_mode;
    let active_layout_style = settings.appearance.ui_layout_style;
    let active_locale = store.locale.get();
    let is_local_ws = store.is_local_workspace();
    let eq_enabled = settings.player.enhancements.equalizer.enabled;
    let eq_preset = settings.player.enhancements.equalizer.preset;

    let mut items = vec![
        CommandItem::new("nav.subscriptions", "Go to Subscriptions")
            .group("Navigation")
            .keywords(["home", "feeds", "channels"]),
        CommandItem::new("nav.channels", "Go to Subscribed Channels")
            .group("Navigation")
            .keywords(["folders", "directory"]),
        CommandItem::new("nav.explore", "Go to Explore")
            .group("Navigation")
            .keywords(["trending", "discover"]),
        CommandItem::new("nav.queue", "Go to Ephemeral Watch Queue")
            .group("Navigation")
            .keywords(["up next", "session"]),
        CommandItem::new("nav.playlists", "Go to Playlists")
            .group("Navigation")
            .keywords(["watch later", "favorites"]),
        CommandItem::new("nav.history", "Go to Watch History")
            .group("Navigation")
            .keywords(["recent", "resume"]),
        CommandItem::new("recap.open", "Open Year in Review (Visual Recap)")
            .group("Navigation")
            .keywords(["recap", "year", "review", "replay", "analytics", "stats"]),
        CommandItem::new("nav.downloads", "Go to Downloads & Offline Library")
            .group("Navigation")
            .keywords(["offline", "mp4", "opus"]),
        CommandItem::new("nav.settings", "Open Settings Window")
            .group("Navigation")
            .shortcut("mod+,")
            .keywords(["preferences", "config"]),
        CommandItem::new(
            "workspace.local",
            "Switch to Local Media Workspace (Music, Videos, Audio)",
        )
        .group("Local Media")
        .checked(is_local_ws)
        .keywords(["local", "music", "videos", "audio", "workspace", "files"]),
        CommandItem::new(
            "workspace.online",
            "Switch to Online Workspace (All Channels)",
        )
        .group("Workspace")
        .checked(!is_local_ws)
        .keywords(["online", "channels", "subscriptions", "workspace"]),
        CommandItem::new(
            "local.open_files",
            "Open Local Video, Music, or Audio Files...",
        )
        .group("Local Media")
        .keywords([
            "open", "local", "files", "video", "music", "audio", "mp4", "flac",
        ]),
        CommandItem::new("local.add_folder", "Add Local Media Folder...")
            .group("Local Media")
            .keywords(["folder", "directory", "scan", "local", "library", "music"]),
        CommandItem::new("tab.new", "Open New Workspace Tab")
            .group("Tabs")
            .shortcut("mod+t"),
        CommandItem::new("tab.duplicate", "Duplicate Active Tab").group("Tabs"),
        CommandItem::new("tab.reopen", "Reopen Last Closed Tab")
            .group("Tabs")
            .shortcut("mod+shift+t"),
        CommandItem::new("tab.group.study", "Group Active Tab: Study")
            .group("Tabs")
            .keywords(["group", "tag", "study"]),
        CommandItem::new("tab.group.research", "Group Active Tab: Research")
            .group("Tabs")
            .keywords(["group", "tag", "research"]),
        CommandItem::new("tab.group.clear", "Clear Active Tab Group")
            .group("Tabs")
            .keywords(["ungroup", "group", "clear"]),
        CommandItem::new("player.toggle", "Play / Pause Active Video")
            .group("Playback")
            .shortcut("k"),
        CommandItem::new("player.stop", "Stop Playback and Reset to 0:00")
            .group("Playback")
            .keywords(["stop", "reset", "pause"]),
        CommandItem::new("player.mute", "Toggle Audio Mute")
            .group("Playback")
            .shortcut("m"),
        CommandItem::new("player.theater", "Toggle Theater Mode")
            .group("Playback")
            .shortcut("t"),
        CommandItem::new("player.fullscreen", "Toggle True Fullscreen Mode")
            .group("Playback")
            .shortcut("f")
            .keywords(["fullscreen", "f11", "edge", "cinema"]),
        CommandItem::new("player.mini", "Toggle Docked Mini-Player")
            .group("Playback")
            .shortcut("mod+p"),
        CommandItem::new("player.pip", "Toggle Floating 16:9 Picture-in-Picture")
            .group("Playback")
            .keywords(["floating", "window", "always on top"]),
        CommandItem::new("player.stats", "Toggle Stats for Nerds")
            .group("Playback")
            .keywords(["codec", "fps", "bitrate"]),
        CommandItem::new("player.next_queue", "Play Next Video in Queue")
            .group("Playback")
            .shortcut("shift+n"),
        CommandItem::new("player.prev_video", "Play Previous Video")
            .group("Playback")
            .shortcut("shift+p"),
        CommandItem::new("player.step_fwd", "Frame Step Forward (Paused)")
            .group("Playback")
            .shortcut("."),
        CommandItem::new("player.step_back", "Frame Step Backward (Paused)")
            .group("Playback")
            .shortcut(","),
        CommandItem::new("player.jump_highlight", "Jump to SponsorBlock Highlight")
            .group("Playback")
            .keywords(["poi", "highlight", "sponsorblock"]),
        CommandItem::new(
            "workspace.shortcuts",
            "Show Keyboard Shortcuts & Vim Reference",
        )
        .group("Workspace")
        .shortcut("shift+/")
        .keywords(["keys", "help", "vim", "bindings"]),
        CommandItem::new("workspace.vim_keymap", "Toggle Vim Keymap Preset")
            .group("Workspace")
            .checked(settings.shortcuts.preset == ShortcutPreset::VimNavigation)
            .keywords(["vim", "hjkl", "shortcuts"]),
        CommandItem::new("workspace.sync_now", "Sync Encrypted Workspace Now")
            .group("Data & Sync")
            .keywords(["crdt", "ecsp", "webdav", "lan"]),
        CommandItem::new("workspace.export_zip", "Export Full ZIP Archive Backup")
            .group("Data & Sync")
            .keywords(["backup", "zip", "export"]),
        CommandItem::new("workspace.open_downloads", "Open Offline Downloads Folder")
            .group("Data & Sync")
            .keywords(["downloads", "folder", "explorer"]),
        CommandItem::new("workspace.check_updates", "Check for App Updates (Opt-In)")
            .group("Data & Sync")
            .keywords(["release", "version", "updater"]),
        CommandItem::new("workspace.new_window", "Open New Ecclesia Tube Window")
            .group("Workspace")
            .shortcut("mod+n"),
        CommandItem::new("player.cinema_dim", "Toggle Lights-Out Cinema Dimming")
            .group("Player Enhancements")
            .shortcut("alt+c")
            .checked(settings.player.enhancements.cinema.enabled)
            .keywords(["lights out", "dim", "theater", "ambient"]),
        CommandItem::new("player.boost", "Toggle Audio Volume Booster (1x-10x)")
            .group("Player Enhancements")
            .shortcut("alt+b")
            .checked(settings.player.enhancements.audio.boost_enabled)
            .keywords(["gain", "bass", "limiter", "loud"]),
        CommandItem::new("player.eq_voice", "Audio EQ: Voice Clarity Preset")
            .group("Player Enhancements")
            .checked(eq_enabled && eq_preset == AudioEqPreset::VoiceClarity)
            .keywords(["eq", "equalizer", "voice", "clarity", "speech", "audio"]),
        CommandItem::new("player.eq_flat", "Audio EQ: Reset to Flat")
            .group("Player Enhancements")
            .checked(!eq_enabled || eq_preset == AudioEqPreset::Flat)
            .keywords(["eq", "equalizer", "flat", "reset", "audio"]),
        CommandItem::new("player.sub_reset", "Subtitle Studio: Reset Style")
            .group("Player Enhancements")
            .keywords(["subtitle", "captions", "studio", "style", "reset"]),
        CommandItem::new("player.filters", "Toggle Real-Time Video Filters")
            .group("Player Enhancements")
            .shortcut("alt+v")
            .checked(settings.player.enhancements.filters.enabled)
            .keywords(["brightness", "contrast", "warm night", "noir"]),
        CommandItem::new("player.loop", "Toggle Whole-Video Repeat Loop")
            .group("Player Enhancements")
            .shortcut("shift+l")
            .checked(store.watch_looping.get())
            .keywords(["repeat", "loop"]),
        CommandItem::new("player.flip", "Flip Video Horizontally (Mirror)")
            .group("Player Enhancements")
            .shortcut("alt+f")
            .checked(settings.player.enhancements.transform.flip_horizontal),
        CommandItem::new("player.rotate", "Rotate Video 90 Degrees Clockwise")
            .group("Player Enhancements")
            .shortcut("alt+r"),
        CommandItem::new("player.screenshot", "Capture Frame Screenshot")
            .group("Player Enhancements")
            .shortcut("alt+s")
            .keywords(["png", "jpeg", "snapshot"]),
        CommandItem::new("explore.refresh", "Refresh Live Explore / Trending")
            .group("Navigation")
            .keywords(["trending", "reload"]),
        CommandItem::new("shell.focus", "Toggle Focus Mode")
            .group("Workspace")
            .shortcut("mod+shift+f")
            .checked(store.focus_mode.get()),
        CommandItem::new("shell.sidebar", "Cycle Navigation Sidebar Mode")
            .group("Workspace")
            .shortcut("mod+b"),
        CommandItem::new("locale.en", "Language: English (LTR)")
            .group("Language")
            .keywords(["english", "ltr"])
            .checked(active_locale == UiLocale::English),
        CommandItem::new("locale.ar", "Language: Arabic (RTL)")
            .group("Language")
            .keywords(["arabic", "rtl", "العربية"])
            .checked(active_locale == UiLocale::Arabic),
        CommandItem::new("icons.monochrome", "Icon Mode: Monochrome")
            .group("Appearance")
            .checked(active_icon_mode == IconColorMode::Monochrome),
        CommandItem::new("icons.luminous", "Icon Mode: Luminous Colors")
            .group("Appearance")
            .checked(active_icon_mode == IconColorMode::LuminousColors),
        CommandItem::new("layout.cinema-modern", "UI Style: Cinema Modern (Default)")
            .group("Appearance")
            .keywords(["layout", "style", "cinema", "modern", "ui", "interface"])
            .checked(active_layout_style == UiLayoutStyle::CinemaModern),
        CommandItem::new("layout.classic-desktop", "UI Style: Classic Desktop")
            .group("Appearance")
            .keywords(["layout", "style", "classic", "desktop", "ui", "interface"])
            .checked(active_layout_style == UiLayoutStyle::ClassicDesktop),
        CommandItem::new(
            "layout.toggle",
            "Switch UI Style (Cinema Modern / Classic Desktop)",
        )
        .group("Appearance")
        .keywords(["layout", "switch", "toggle", "cinema", "classic"]),
    ];

    let themes = [
        (
            "theme.studio-light",
            "Theme: Studio Light",
            ThemeFamily::StudioLight,
        ),
        (
            "theme.cinema-dark",
            "Theme: Cinema Dark",
            ThemeFamily::CinemaDark,
        ),
        (
            "theme.quiet-light",
            "Theme: Quiet Light",
            ThemeFamily::QuietLight,
        ),
        (
            "theme.quiet-dark",
            "Theme: Quiet Dark",
            ThemeFamily::QuietDark,
        ),
        (
            "theme.oled-black",
            "Theme: OLED Pure Black",
            ThemeFamily::OledBlack,
        ),
        (
            "theme.warm-paper",
            "Theme: Warm Paper",
            ThemeFamily::WarmPaper,
        ),
        (
            "theme.midnight-slate",
            "Theme: Midnight Slate",
            ThemeFamily::MidnightSlate,
        ),
        (
            "theme.hc-light",
            "Theme: High Contrast Light",
            ThemeFamily::HighContrastLight,
        ),
        (
            "theme.hc-dark",
            "Theme: High Contrast Dark",
            ThemeFamily::HighContrastDark,
        ),
    ];
    for (id, label, fam) in themes {
        items.push(
            CommandItem::new(id, label)
                .group("Themes")
                .checked(active_theme == fam),
        );
    }

    for style in AppIconStyle::ALL {
        items.push(
            CommandItem::new(
                format!("appicon.{}", style.id()),
                format!("App Icon: {}", style.label()),
            )
            .group("App Icons (Live Swap)")
            .keywords(["icon", style.short_label()])
            .checked(active_icon == style),
        );
    }

    let tab_styles = [
        (
            "tabstyle.capsules",
            "Tab Bar Style: Capsules",
            TabBarStyle::Capsules,
        ),
        (
            "tabstyle.elevated",
            "Tab Bar Style: Elevated",
            TabBarStyle::Elevated,
        ),
        ("tabstyle.fluid", "Tab Bar Style: Fluid", TabBarStyle::Fluid),
        (
            "tabstyle.outlined",
            "Tab Bar Style: Outlined",
            TabBarStyle::Outlined,
        ),
        (
            "tabstyle.indigo",
            "Tab Bar Style: Indigo Track",
            TabBarStyle::IndigoTrack,
        ),
        (
            "tabstyle.floating-light",
            "Tab Bar Style: Floating Light",
            TabBarStyle::FloatingLight,
        ),
        (
            "tabstyle.floating-dark",
            "Tab Bar Style: Floating Dark",
            TabBarStyle::FloatingDark,
        ),
    ];
    for (id, label, style) in tab_styles {
        items.push(
            CommandItem::new(id, label)
                .group("Tab Bar Styles")
                .checked(active_tab_style == style),
        );
    }

    items
}

fn dispatch_command(store: AppStore, id: &str) {
    match id {
        "nav.subscriptions" => store.navigate(AppRoute::Subscriptions),
        "nav.channels" => store.navigate(AppRoute::Channels),
        "nav.explore" => store.navigate(AppRoute::Explore),
        "nav.queue" => store.navigate(AppRoute::Queue),
        "nav.playlists" => store.navigate(AppRoute::Playlists),
        "nav.history" => store.navigate(AppRoute::History),
        "recap.open" => store.open_year_recap(),
        "nav.downloads" => store.navigate(AppRoute::Downloads),
        "nav.settings" => store.open_settings(SettingsCategory::Appearance),
        "workspace.local" => store.switch_to_local_workspace(),
        "workspace.online" => store.switch_to_online_workspace(),
        "local.open_files" => store.open_local_media_files_picker(),
        "local.add_folder" => store.add_local_media_folder_picker(),
        "tab.new" => store.open_tab(AppRoute::Subscriptions, None, true),
        "tab.duplicate" => store.duplicate_active_tab(),
        "tab.reopen" => store.reopen_closed_tab(),
        "tab.group.study" => {
            let id = store.active_tab_id.get_untracked();
            store.set_tab_group(&id, Some("Study".to_owned()));
        }
        "tab.group.research" => {
            let id = store.active_tab_id.get_untracked();
            store.set_tab_group(&id, Some("Research".to_owned()));
        }
        "tab.group.clear" => {
            let id = store.active_tab_id.get_untracked();
            store.set_tab_group(&id, None);
        }
        "player.toggle" => store.toggle_play_pause(),
        "player.stop" => store.stop_playback(),
        "player.mute" => store.toggle_mute(),
        "player.theater" => {
            store.viewing_mode.update(|m| {
                *m = match *m {
                    ViewingMode::Theatre => ViewingMode::Standard,
                    _ => ViewingMode::Theatre,
                };
            });
        }
        "player.fullscreen" => store.toggle_fullscreen(),
        "player.mini" => store.toggle_mini_player(),
        "player.pip" => store.pip_window_open.update(|v| *v = !*v),
        "player.stats" => store.toggle_stats_for_nerds(),
        "player.next_queue" => store.play_next_in_queue(),
        "player.prev_video" => store.play_previous_video(),
        "player.step_fwd" => store.step_frame(1),
        "player.step_back" => store.step_frame(-1),
        "player.jump_highlight" => store.jump_to_sponsor_highlight(),
        "workspace.shortcuts" => store.shortcuts_modal_open.update(|v| *v = !*v),
        "workspace.vim_keymap" => {
            let next = if store
                .settings
                .with_untracked(|s| s.shortcuts.preset == ShortcutPreset::VimNavigation)
            {
                ShortcutPreset::DefaultDesktop
            } else {
                ShortcutPreset::VimNavigation
            };
            store.set_shortcut_preset(next);
        }
        "workspace.sync_now" => store.sync_now(),
        "workspace.export_zip" => store.export_full_zip_backup(),
        "workspace.open_downloads" => store.open_downloads_folder(),
        "workspace.check_updates" => store.check_for_updates(),
        "workspace.new_window" => store.spawn_new_window(),
        "player.cinema_dim" => store.toggle_cinema_dimming(),
        "player.boost" => store.toggle_volume_boost(),
        "player.eq_voice" => store.apply_audio_eq_preset(AudioEqPreset::VoiceClarity),
        "player.eq_flat" => store.reset_audio_equalizer(),
        "player.sub_reset" => store.reset_subtitle_style(),
        "player.filters" => store.toggle_video_filters(),
        "player.loop" => store.toggle_loop_video(),
        "player.flip" => store.flip_video_horizontal(),
        "player.rotate" => store.rotate_video_90(),
        "player.screenshot" => store.capture_screenshot(),
        "explore.refresh" => store.refresh_explore(),
        "shell.focus" => store.toggle_focus_mode(),
        "shell.sidebar" => store.cycle_sidebar_mode(),
        "locale.en" => store.set_ui_locale(UiLocale::English),
        "locale.ar" => store.set_ui_locale(UiLocale::Arabic),
        "icons.monochrome" => store.set_icon_color_mode(IconColorMode::Monochrome),
        "icons.luminous" => store.set_icon_color_mode(IconColorMode::LuminousColors),
        "layout.cinema-modern" => store.set_ui_layout_style(UiLayoutStyle::CinemaModern),
        "layout.classic-desktop" => store.set_ui_layout_style(UiLayoutStyle::ClassicDesktop),
        "layout.toggle" => store.toggle_ui_layout_style(),
        "theme.studio-light" => store.set_theme_family(ThemeFamily::StudioLight),
        "theme.cinema-dark" => store.set_theme_family(ThemeFamily::CinemaDark),
        "theme.quiet-light" => store.set_theme_family(ThemeFamily::QuietLight),
        "theme.quiet-dark" => store.set_theme_family(ThemeFamily::QuietDark),
        "theme.oled-black" => store.set_theme_family(ThemeFamily::OledBlack),
        "theme.warm-paper" => store.set_theme_family(ThemeFamily::WarmPaper),
        "theme.midnight-slate" => store.set_theme_family(ThemeFamily::MidnightSlate),
        "theme.hc-light" => store.set_theme_family(ThemeFamily::HighContrastLight),
        "theme.hc-dark" => store.set_theme_family(ThemeFamily::HighContrastDark),
        "tabstyle.capsules" => store.set_tab_bar_style(TabBarStyle::Capsules),
        "tabstyle.elevated" => store.set_tab_bar_style(TabBarStyle::Elevated),
        "tabstyle.fluid" => store.set_tab_bar_style(TabBarStyle::Fluid),
        "tabstyle.outlined" => store.set_tab_bar_style(TabBarStyle::Outlined),
        "tabstyle.indigo" => store.set_tab_bar_style(TabBarStyle::IndigoTrack),
        "tabstyle.floating-light" => store.set_tab_bar_style(TabBarStyle::FloatingLight),
        "tabstyle.floating-dark" => store.set_tab_bar_style(TabBarStyle::FloatingDark),
        other => {
            if let Some(code) = other.strip_prefix("appicon.")
                && let Some(style) = AppIconStyle::ALL.into_iter().find(|s| s.id() == code)
            {
                store.set_app_icon(style);
            }
        }
    }
}
