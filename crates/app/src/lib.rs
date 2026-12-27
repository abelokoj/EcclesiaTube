//! Native Shell (NSH) 0.11 pure-Rust desktop application crate for Ecclesia Tube.

pub mod app_icon;
mod shell;
mod state;
mod state_media_hub;
mod state_parity;
pub mod ui;
mod views;

use nsh_base::{button, theme};
use nsh_core::desktop::{
    TitleBarControls, TitleBarOptions, TitleBarStyle, WindowAttributes, WindowKind, WindowPosition,
};
use nsh_core::element::Root;
use nsh_core::element::desktop::{current_window, quit, window as desktop_window};
use nsh_core::prelude::*;

use crate::app_icon::{apply_process_icon, refresh_open_window_icons};
use crate::shell::{
    command_palette::command_palette,
    mini_player::{docked_mini_player, floating_pip_window},
    omnibar::omnibar,
    overlays::shell_modals,
    sidebar::sidebar,
    title_bar::{title_bar, title_bar_popovers},
    tray_menu::bind_desktop_integrations,
};
use crate::state::{AppRoute, AppStore, SidebarMode};
use crate::ui::i18n::layout_direction;
use crate::views::{
    browse::{channels_view, explore_view, hashtag_view, search_results_view, subscriptions_view},
    channel::channel_view,
    library::{downloads_view, history_view, playlists_view, queue_view, remote_playlist_view},
    local_media::local_media_view,
    recap::recap_view,
    settings::settings_window,
    watch::watch_view,
};

/// Stores a startup URL or `ecclesiatube://` deep-link passed on the command line so the
/// root [`AppStore`] routes to it right after initial hydration.
pub fn set_startup_deep_link(url: String) {
    state_parity::set_startup_deep_link(url);
}

/// Application identifier shared with `app/nsh.json` and platform data directories.
pub const APP_ID: &str = "com.ecclesiasoft.ecclesiatube";

/// Registers Ecclesia Tube's pure-native Windows Direct2D `libmpv` video surface component
/// (`ecclesia.video-surface`) with NSH's platform `Components` registry before app startup.
#[cfg(target_os = "windows")]
pub fn register_native_components(components: &nsh_platform_windows::Components) {
    ecclesia_tube_player_win::register(
        components,
        state::shared_mpv_engine(),
        state::surface_interaction_callback(),
    );
}

#[native_module("ecclesia_tube/app")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// Root NSH desktop component for Ecclesia Tube (real local SQLite + live network extraction).
#[component]
pub fn App() -> impl IntoElement {
    let store = AppStore::new(false);
    mount_shell(store)
}

/// Deterministic offline NSH desktop component backed by in-memory study fixtures for headless tests.
#[component]
pub fn TestApp() -> impl IntoElement {
    let store = AppStore::new(true);
    mount_shell(store)
}

fn mount_shell(store: AppStore) -> impl IntoElement {
    provide_context(store);
    nsh_base::set_scrollbar_theme(Some(crate::ui::desktop_scrollbar_theme()));

    // Bind reactive System Tray, Application Menu, and desktop keyboard shortcuts across all windows.
    bind_desktop_integrations(store);

    // Configure frameless Precision Miter title bar and minimum window size for the main OS window.
    let mut tb = TitleBarOptions::default();
    tb.style = TitleBarStyle::Hidden;
    tb.controls = TitleBarControls::App;
    tb.height = Some(px(40.0));

    let mut attrs = WindowAttributes::default();
    attrs.title_bar = Some(tb);
    attrs.min_size = Some(Some(size(px(960.0), px(600.0))));

    let main_window = desktop_window()
        .id("main")
        .kind(WindowKind::Normal)
        .title("Ecclesia Tube")
        .default_size(size(px(1340.0), px(840.0)))
        .default_position(WindowPosition::Center)
        .attributes(attrs)
        .open(true)
        .on_open_change(|ev| {
            if !ev.open {
                quit();
            }
        })
        .content(move || {
            let main_win = current_window();
            store.bind_main_window(main_win);

            let initial_icon = store.settings.with_untracked(|s| s.appearance.app_icon);
            apply_process_icon(initial_icon);
            let icon_applied = std::rc::Rc::new(std::cell::Cell::new(false));
            effect(move || {
                if !icon_applied.get() && current_window().state().is_some() {
                    icon_applied.set(true);
                    refresh_open_window_icons();
                }
            });

            let is_fullscreen = computed(move || store.is_fullscreen());

            view()
                .flex_1()
                .w_full()
                .h_full()
                .relative()
                .bg(move || theme().background)
                .text_color(move || theme().foreground)
                .direction(move || layout_direction(store.locale.get()))
                // Zone 1: Unified Precision Miter title bar + 7-style power tab bar (hidden in true fullscreen)
                .child(when(move || !is_fullscreen.get(), move || title_bar(store)))
                // Zone 2: Omnibar (hidden in true fullscreen)
                .child(when(move || !is_fullscreen.get(), move || omnibar(store)))
                // Zones 3-5: 3-Click Collapsible Sidebar (unmounted when Hidden or fullscreen) + Primary Content Stage
                .child(
                    view()
                        .flex_1()
                        .w_full()
                        .flex_row()
                        .overflow_hidden()
                        .child(when(
                            move || {
                                !is_fullscreen.get()
                                    && !matches!(store.sidebar_mode.get(), SidebarMode::Hidden)
                            },
                            move || sidebar(store),
                        ))
                        .child(
                            view()
                                .flex_1()
                                .h_full()
                                .overflow_hidden()
                                .bg(move || theme().background)
                                .on_wheel(move |ev: &WheelEvent| {
                                    if (ev.modifiers.ctrl || ev.modifiers.cmd)
                                        && store.is_grid_zoom_route()
                                    {
                                        let (_, dy) = ev.delta.xy();
                                        if dy < -0.01 {
                                            store.adjust_grid_zoom(10);
                                        } else if dy > 0.01 {
                                            store.adjust_grid_zoom(-10);
                                        }
                                    }
                                })
                                .on_pinch(move |ev: &PinchEvent| {
                                    if store.is_grid_zoom_route() {
                                        let delta = ev.delta.0;
                                        if delta > 0.02 {
                                            store.adjust_grid_zoom(10);
                                        } else if delta < -0.02 {
                                            store.adjust_grid_zoom(-10);
                                        }
                                    }
                                })
                                .child(dynamic(move || match store.current_route() {
                                    AppRoute::Subscriptions => {
                                        subscriptions_view(store).into_element()
                                    }
                                    AppRoute::Channels => channels_view(store).into_element(),
                                    AppRoute::Explore => explore_view(store).into_element(),
                                    AppRoute::Search(_) => {
                                        search_results_view(store).into_element()
                                    }
                                    AppRoute::Hashtag(_) => hashtag_view(store).into_element(),
                                    AppRoute::Channel(_) => channel_view(store).into_element(),
                                    AppRoute::Watch(_) => watch_view(store).into_element(),
                                    AppRoute::Queue => queue_view(store).into_element(),
                                    AppRoute::Playlists => playlists_view(store).into_element(),
                                    AppRoute::RemotePlaylist(_) => {
                                        remote_playlist_view(store).into_element()
                                    }
                                    AppRoute::History => history_view(store).into_element(),
                                    AppRoute::Downloads => {
                                        downloads_view(store, false).into_element()
                                    }
                                    AppRoute::Offline => downloads_view(store, true).into_element(),
                                    AppRoute::LocalMedia => local_media_view(store).into_element(),
                                    AppRoute::Recap => recap_view(store).into_element(),
                                })),
                        ),
                )
                // Transient global status toast
                .child(dynamic(move || {
                    store.status_toast.get().map(|msg| {
                        view()
                            .absolute()
                            .bottom_4()
                            .left_4()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().popover)
                            .child(
                                text(msg)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().popover_foreground),
                            )
                            .child(
                                button()
                                    .accessibility_label("Dismiss notification")
                                    .on_press(move || store.status_toast.set(None))
                                    .px_1()
                                    .rounded_sm()
                                    .hover(|s| s.bg(move || theme().accent))
                                    .child(
                                        text("Dismiss")
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    ),
                            )
                    })
                }))
                // Floating overlays inside the main window
                .child(title_bar_popovers(store))
                .child(docked_mini_player(store))
                .child(command_palette(store))
                .child(shell_modals(store))
        });

    // NSH 0.11 Window Model v2: declare top-level OS windows explicitly under the invisible app host.
    view()
        .flex_1()
        .child(main_window)
        .child(floating_pip_window(store))
        .child(settings_window(store))
}

/// Constructs the configured NSH [`Root`] for launching Ecclesia Tube in production mode.
#[must_use]
pub fn root() -> Root {
    Root::of::<App>().app_id(APP_ID)
}

/// Constructs an isolated offline NSH [`Root`] populated with deterministic in-memory fixtures
/// for headless UI integration tests without live network traffic.
#[must_use]
pub fn test_root() -> Root {
    Root::of::<TestApp>().app_id(APP_ID)
}

#[cfg(test)]
mod tests {
    use ecclesia_tube_core::{AppIconStyle, TabBarStyle, ThemeFamily, UiLayoutStyle, VideoId};
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    use crate::shell::mini_player::floating_pip_surface;
    use crate::state::{AppRoute, AppStore, EnhancementPopover, SettingsCategory};
    use crate::ui::i18n::UiLocale;
    use crate::views::settings::settings_panel_surface;

    use super::*;

    #[component]
    fn TestShellApp() -> impl IntoElement {
        let store = AppStore::new(true);
        mount_shell(store)
    }

    #[component]
    fn TestArabicRtlApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.set_theme_family(ThemeFamily::StudioLight);
        store.set_ui_locale(UiLocale::Arabic);
        store.set_tab_bar_style(TabBarStyle::Outlined);
        mount_shell(store)
    }

    #[component]
    fn TestWatchStageApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.update_settings(|s| {
            s.enrichment.sponsorblock_enabled = true;
            s.enrichment.dearrow_titles_enabled = true;
            s.enrichment.return_dislikes_enabled = true;
        });
        let vid = VideoId::try_new("ecclStudy01").expect("valid video id");
        store.open_watch_by_id(vid, None, 0);
        // Trigger SponsorBlock auto-skip into the sponsor segment (195..255s).
        store.seek_to(210.0);
        store.stats_for_nerds.set(true);
        mount_shell(store)
    }

    #[component]
    fn TestSettingsPickerApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.set_app_icon(AppIconStyle::StudioCinema);
        store.settings_category.set(SettingsCategory::Appearance);
        settings_panel_surface(store)
    }

    #[component]
    fn TestSettingsSearchApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.settings_search.set("sponsorblock".to_owned());
        settings_panel_surface(store)
    }

    #[component]
    fn TestQueueVsPlaylistsApp() -> impl IntoElement {
        let store = AppStore::new(true);
        let first = store
            .feed_items
            .with_untracked(|items| items.first().map(|f| f.video.clone()))
            .expect("seeded feed item");
        store.enqueue_video(first);
        store.navigate(AppRoute::Queue);
        mount_shell(store)
    }

    #[component]
    fn TestCommandPaletteApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.command_palette_open.set(true);
        mount_shell(store)
    }

    fn desktop_config(root: Root) -> EngineConfig {
        EngineConfig {
            viewport: Size::new(Points(1280.0), Points(800.0)),
            ..EngineConfig::new(root)
        }
    }

    #[test]
    fn headless_root_mounts_full_desktop_shell() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<TestShellApp>()))
            .map_err(|e| e.to_string())?;
        app.wait_for("Subscriptions")?;
        assert!(app.shows("Open Systems Lab"));
        assert!(app.shows("Ctrl+K"));
        Ok(())
    }

    #[test]
    fn headless_locale_ar_rtl_and_light_theme_mount_cleanly() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<TestArabicRtlApp>()))
            .map_err(|e| e.to_string())?;
        app.wait_for("الاشتراكات")?;
        assert!(app.shows("الإعدادات"));
        Ok(())
    }

    #[test]
    fn headless_watch_stage_renders_sponsorblock_dearrow_ryd_and_stats() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<TestWatchStageApp>()))
            .map_err(|e| e.to_string())?;
        app.wait_for("Unskip")?;
        assert!(app.shows("DeArrow Clean Title"));
        assert!(app.shows("Stats for Nerds"));
        assert!(app.shows("Chapters"));
        Ok(())
    }

    #[test]
    fn headless_settings_renders_six_variant_v4_icon_picker_and_live_search() -> Result<(), String>
    {
        let mut picker = Headless::start(desktop_config(Root::of::<TestSettingsPickerApp>()))
            .map_err(|e| e.to_string())?;
        picker.wait_for("Application Icon (Live OS-Wide Swap)")?;
        assert!(picker.shows("Sapphire"));
        assert!(picker.shows("Gold Onyx"));
        assert!(picker.shows("Ruby Pearl"));
        assert!(picker.shows("Jade"));
        assert!(picker.shows("Amethyst"));
        assert!(picker.shows("Cinema"));

        let mut search = Headless::start(desktop_config(Root::of::<TestSettingsSearchApp>()))
            .map_err(|e| e.to_string())?;
        search.wait_for("Community Enrichment")?;
        Ok(())
    }

    #[component]
    fn TestEnhancementsWatchApp() -> impl IntoElement {
        let store = AppStore::new(true);
        let vid = VideoId::try_new("ecclStudy01").expect("valid video id");
        store.open_watch_by_id(vid, None, 0);
        store
            .active_enhancement_popover
            .set(EnhancementPopover::AudioBoost);
        store.toggle_cinema_dimming();
        mount_shell(store)
    }

    #[component]
    fn TestPlayerEnhancementsSettingsApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.settings_category.set(SettingsCategory::Player);
        settings_panel_surface(store)
    }

    #[test]
    fn headless_ephemeral_queue_and_command_palette_mount_cleanly() -> Result<(), String> {
        let mut queue = Headless::start(desktop_config(Root::of::<TestQueueVsPlaylistsApp>()))
            .map_err(|e| e.to_string())?;
        queue.wait_for("Promote to Playlist")?;
        assert!(queue.shows("Clear Queue"));

        let mut palette = Headless::start(desktop_config(Root::of::<TestCommandPaletteApp>()))
            .map_err(|e| e.to_string())?;
        palette.wait_for("Go to Subscriptions")?;
        Ok(())
    }

    #[component]
    fn TestFullscreenWatchApp() -> impl IntoElement {
        let store = AppStore::new(true);
        let vid = VideoId::try_new("ecclStudy01").expect("valid video id");
        store.open_watch_by_id(vid, None, 0);
        store.toggle_fullscreen();
        mount_shell(store)
    }

    #[test]
    fn headless_watch_enhancements_and_settings_mount_cleanly() -> Result<(), String> {
        let mut watch = Headless::start(desktop_config(Root::of::<TestEnhancementsWatchApp>()))
            .map_err(|e| e.to_string())?;
        watch.wait_for("Audio Booster & 10-Band EQ")?;
        assert!(watch.shows("10-Band Parametric Equalizer"));
        assert!(watch.shows("Peak Limiter (-0.5 dBTP)"));
        assert!(watch.shows("Lights On (Esc)"));
        // Verify the centered responsive HUD tools pill opens Capture Screenshot even at compact stage width
        if watch.shows("Tools (9)") {
            watch.press("label:Toggle enhancement tools drawer")?;
        }
        watch.wait_for("label:Capture Screenshot")?;
        watch.wait_for("label:Fullscreen (F)")?;
        watch.wait_for("label:HUD Pinned (click to auto-hide like taskbar)")?;
        assert!(!watch.shows("Return to Watch video stage"));

        let mut fs_watch = Headless::start(desktop_config(Root::of::<TestFullscreenWatchApp>()))
            .map_err(|e| e.to_string())?;
        fs_watch.wait_for("Exit Fullscreen (Esc / F)")?;
        assert!(!fs_watch.shows("Subscriptions"));
        assert!(!fs_watch.shows("Return to Watch video stage"));

        let mut settings = Headless::start(desktop_config(Root::of::<
            TestPlayerEnhancementsSettingsApp,
        >()))
        .map_err(|e| e.to_string())?;
        settings.wait_for("Player Enhancements: Playback, Codecs & Autoplay")?;
        assert!(settings.shows("Preferred Video Codec"));
        assert!(settings.shows("Scroll-Activated Mini-Player"));
        assert!(settings.shows("libmpv (Native)"));
        Ok(())
    }

    #[component]
    fn TestResizablePipApp() -> impl IntoElement {
        let store = AppStore::new(true);
        let vid = VideoId::try_new("ecclStudy01").expect("valid video id");
        store.open_watch_by_id(vid, None, 45);
        store.libmpv_available.set(true);
        store.pip_window_open.set(true);
        floating_pip_surface(store)
    }

    #[test]
    fn headless_floating_pip_mounts_live_video_controls_and_resize_grip() -> Result<(), String> {
        let mut pip = Headless::start(EngineConfig {
            viewport: Size::new(Points(480.0), Points(270.0)),
            ..EngineConfig::new(Root::of::<TestResizablePipApp>())
        })
        .map_err(|e| e.to_string())?;
        pip.wait_for("label:Return to Watch")?;
        pip.wait_for("label:Resize Picture-in-Picture window")?;
        pip.wait_for("label:PiP playback timeline")?;
        pip.wait_for("label:Close Picture-in-Picture")?;
        pip.wait_for("label:Play or pause PiP")?;
        pip.wait_for("label:Seek backward 5 seconds")?;
        pip.wait_for("label:Seek forward 5 seconds")?;
        pip.wait_for("label:Toggle PiP mute")?;
        pip.wait_for("label:PiP volume")?;
        pip.wait_for("label:PiP playback speed")?;
        pip.wait_for("label:Open in Fullscreen")?;
        assert!(pip.shows("Zero-Airspace DirectComposition Video Pipelines in Pure Rust"));
        Ok(())
    }

    #[component]
    fn TestHiddenSidebarClassicDesktopApp() -> impl IntoElement {
        let store = AppStore::new(true);
        assert_eq!(store.ui_layout_style(), UiLayoutStyle::CinemaModern);
        assert_eq!(store.sidebar_mode.get_untracked(), SidebarMode::Expanded);
        store.cycle_sidebar_mode();
        assert_eq!(store.sidebar_mode.get_untracked(), SidebarMode::Rail);
        store.cycle_sidebar_mode();
        assert_eq!(store.sidebar_mode.get_untracked(), SidebarMode::Hidden);
        store.set_ui_layout_style(UiLayoutStyle::ClassicDesktop);
        assert_eq!(store.ui_layout_style(), UiLayoutStyle::ClassicDesktop);
        mount_shell(store)
    }

    #[component]
    fn TestSidebarCycleBackToExpandedCinemaModernApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.cycle_sidebar_mode();
        store.cycle_sidebar_mode();
        store.cycle_sidebar_mode();
        assert_eq!(store.sidebar_mode.get_untracked(), SidebarMode::Expanded);
        store.toggle_ui_layout_style();
        assert_eq!(store.ui_layout_style(), UiLayoutStyle::ClassicDesktop);
        store.toggle_ui_layout_style();
        assert_eq!(store.ui_layout_style(), UiLayoutStyle::CinemaModern);
        mount_shell(store)
    }

    #[test]
    fn headless_sidebar_three_click_cycle_and_ui_layout_style_switch() -> Result<(), String> {
        let mut hidden_classic = Headless::start(desktop_config(Root::of::<
            TestHiddenSidebarClassicDesktopApp,
        >()))
        .map_err(|e| e.to_string())?;
        hidden_classic.wait_for("Ctrl+K")?;
        assert!(!hidden_classic.shows("Subscription folders"));

        let mut expanded_modern = Headless::start(desktop_config(Root::of::<
            TestSidebarCycleBackToExpandedCinemaModernApp,
        >()))
        .map_err(|e| e.to_string())?;
        expanded_modern.wait_for("Subscription folders")?;
        assert!(expanded_modern.shows("Ctrl+K"));
        Ok(())
    }

    #[component]
    fn TestGridZoomAndChannelHomeApp() -> impl IntoElement {
        let store = AppStore::new(true);
        assert_eq!(store.grid_zoom_percent(), 100);
        store.adjust_grid_zoom(20);
        assert_eq!(store.grid_zoom_percent(), 120);
        assert!((store.grid_card_width_px(300.0) - 360.0).abs() < 0.5);
        store.adjust_grid_zoom(-40);
        assert_eq!(store.grid_zoom_percent(), 80);
        assert!((store.grid_card_width_px(300.0) - 240.0).abs() < 0.5);
        store.reset_grid_zoom();
        assert_eq!(store.grid_zoom_percent(), 100);
        let cid = ecclesia_tube_core::ChannelId::try_new("UC_ecclesia_open_study")
            .expect("valid channel id");
        store.open_channel(cid, Some("Open Systems Lab".to_owned()));
        mount_shell(store)
    }

    #[test]
    fn headless_grid_zoom_and_channel_home_tab_mount_cleanly() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<TestGridZoomAndChannelHomeApp>()))
            .map_err(|e| e.to_string())?;
        app.wait_for("Open Systems Lab")?;
        assert!(app.shows("Home"));
        assert!(app.shows("Videos"));
        assert!(app.shows("Shorts"));
        assert!(app.shows("Live"));
        assert!(app.shows("Playlists"));
        assert!(app.shows("Podcasts"));
        assert!(app.shows("Releases"));
        Ok(())
    }

    #[component]
    fn TestPlaylistSaveCombineAndDurationApp() -> impl IntoElement {
        use crate::state::{PlaylistDurationStats, format_playlist_total_time};
        use crate::state_parity::extract_playlist_id_from_input;
        use ecclesia_tube_core::{PlaylistEntry, PlaylistId, PlaylistSummary};

        // 1. Playlist URL and raw ID parser
        assert_eq!(
            extract_playlist_id_from_input("https://www.youtube.com/playlist?list=PLVflNnaHsFWQ")
                .as_ref()
                .map(PlaylistId::as_str),
            Some("PLVflNnaHsFWQ")
        );
        assert_eq!(
            extract_playlist_id_from_input(
                "https://www.youtube.com/watch?v=CROsRH_tC9k&list=PLVflNnaHsFWQ&index=2"
            )
            .as_ref()
            .map(PlaylistId::as_str),
            Some("PLVflNnaHsFWQ")
        );
        assert_eq!(
            extract_playlist_id_from_input("PLVflNnaHsFWQ")
                .as_ref()
                .map(PlaylistId::as_str),
            Some("PLVflNnaHsFWQ")
        );
        assert!(extract_playlist_id_from_input("   ").is_none());

        // 2. Save remote playlist + merge two playlists with automatic deduplication
        let store = AppStore::new(true);
        let seeded: Vec<_> = store
            .feed_items
            .with_untracked(|items| items.iter().take(2).map(|f| f.video.clone()).collect());
        assert!(seeded.len() >= 2);
        let remote_a = PlaylistSummary {
            id: PlaylistId::try_new("PLSeriesOne01").expect("pl id"),
            title: "Series One".to_owned(),
            description: "First teaching series".to_owned(),
            item_count: 1,
            thumbnail_url: seeded[0].thumbnail_url.clone(),
            is_local: false,
            is_protected: false,
            updated_at_unix: 0,
        };
        let entries_a = vec![PlaylistEntry {
            entry_id: "a:0".to_owned(),
            video: seeded[0].clone(),
            position: 0,
            added_at_unix: 0,
        }];
        store.save_youtube_playlist_as_local(remote_a, Some(entries_a));
        let saved_a_id = store
            .active_playlist_id
            .get_untracked()
            .expect("saved A active");

        let remote_b = PlaylistSummary {
            id: PlaylistId::try_new("PLSeriesTwo02").expect("pl id"),
            title: "Series Two".to_owned(),
            description: "Second series with overlap".to_owned(),
            item_count: 2,
            thumbnail_url: seeded[1].thumbnail_url.clone(),
            is_local: false,
            is_protected: false,
            updated_at_unix: 0,
        };
        let entries_b = vec![
            PlaylistEntry {
                entry_id: "b:0".to_owned(),
                video: seeded[0].clone(),
                position: 0,
                added_at_unix: 0,
            },
            PlaylistEntry {
                entry_id: "b:1".to_owned(),
                video: seeded[1].clone(),
                position: 1,
                added_at_unix: 0,
            },
        ];
        store.save_youtube_playlist_as_local(remote_b, Some(entries_b));
        let saved_b_id = store
            .active_playlist_id
            .get_untracked()
            .expect("saved B active");

        // Combining Series B into Series A should skip duplicate seeded[0] and add seeded[1].
        store.merge_local_playlist_into(&saved_b_id, &saved_a_id);
        let combined = store
            .playlist_entries
            .with_untracked(|m| m.get(saved_a_id.as_str()).cloned().unwrap_or_default());
        assert_eq!(combined.len(), 2);

        // 3. Playlist time-to-finish calculator + speed scaling
        let stats = store.compute_playlist_duration_stats(&combined);
        let expected_total =
            seeded[0].duration_secs.unwrap_or(0) + seeded[1].duration_secs.unwrap_or(0);
        assert_eq!(stats.total_secs, expected_total);
        assert_eq!(stats.known_count, 2);
        assert_eq!(PlaylistDurationStats::time_at_speed(3_600, 1.5), 2_400);
        assert_eq!(PlaylistDurationStats::time_at_speed(3_600, 2.0), 1_800);
        assert_eq!(format_playlist_total_time(5_400), "1h 30m");
        assert_eq!(format_playlist_total_time(90_000), "1d 1h 00m");

        store.active_playlist_id.set(Some(saved_a_id));
        store.playlist_duration_speed.set(1.5);
        store.navigate(AppRoute::Playlists);
        mount_shell(store)
    }

    #[test]
    fn headless_playlist_save_combine_and_duration_calculator() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<
            TestPlaylistSaveCombineAndDurationApp,
        >()))
        .map_err(|e| e.to_string())?;
        app.wait_for("Series One")?;
        assert!(app.shows("+ Combine Playlist..."));
        assert!(app.shows("Import YouTube"));
        assert!(app.shows("Import FreeShow"));
        assert!(app.shows("1.5x"));
        assert!(app.shows("2.0x"));
        Ok(())
    }

    #[component]
    fn TestTypographySettingsApp() -> impl IntoElement {
        use crate::ui::theme::compute_effective_font_scale;
        use ecclesia_tube_core::{format_font_size_pt, parse_font_size_pt};

        assert!((compute_effective_font_scale(100, 14.0) - 1.0).abs() < 0.001);
        assert!((compute_effective_font_scale(100, 21.0) - 1.5).abs() < 0.001);
        assert!((compute_effective_font_scale(120, 14.0) - 1.2).abs() < 0.001);
        assert_eq!(parse_font_size_pt("12.34"), Some(12.34));
        assert_eq!(parse_font_size_pt("12.34 pt"), Some(12.34));
        assert_eq!(parse_font_size_pt("12,34"), Some(12.34));
        assert_eq!(parse_font_size_pt("invalid"), None);
        assert_eq!(format_font_size_pt(12.34), "12.34");
        assert_eq!(format_font_size_pt(14.0), "14");

        let store = AppStore::new(true);
        store.set_app_font_family(Some("Georgia".to_owned()));
        store.set_app_font_size_pt(12.34);
        assert_eq!(
            store.settings.with_untracked(|s| s
                .appearance
                .font_family
                .as_deref()
                .map(str::to_owned)),
            Some("Georgia".to_owned())
        );
        assert!(
            (store.settings.with_untracked(|s| s.appearance.font_size_pt) - 12.34).abs() < 0.001
        );
        store.settings_category.set(SettingsCategory::Appearance);
        settings_panel_surface(store)
    }

    #[test]
    fn headless_typography_settings_picker_and_font_scale() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<TestTypographySettingsApp>()))
            .map_err(|e| e.to_string())?;
        app.wait_for("App Typography (Font Family & Default Font Size)")?;
        assert!(app.shows("Active Font: Georgia (12.34 pt)"));
        assert!(app.shows("System Default (OS UI Font)"));
        assert!(app.shows("Left Sidebar & Subscribed Channels"));
        assert!(app.shows("3 per row"));
        Ok(())
    }

    #[component]
    fn TestResizableSidebarChannelsGridApp() -> impl IntoElement {
        use ecclesia_tube_core::SidebarChannelsLayout;

        let store = AppStore::new(true);
        store.set_sidebar_width_live(260.0);
        store.commit_sidebar_width();
        assert!((store.sidebar_width_px.get_untracked() - 260.0).abs() < 0.5);
        store.set_sidebar_channels_layout(SidebarChannelsLayout::Grid);
        store.set_sidebar_channels_grid_columns(4);
        assert_eq!(store.sidebar_channels_grid_columns(), 4);
        mount_shell(store)
    }

    #[test]
    fn headless_resizable_sidebar_and_channels_grid_mount_cleanly() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<
            TestResizableSidebarChannelsGridApp,
        >()))
        .map_err(|e| e.to_string())?;
        app.wait_for("label:Resize Left Sidebar")?;
        app.wait_for("label:Grid view (larger channel icons)")?;
        app.wait_for("label:Open Systems Lab")?;
        Ok(())
    }

    #[component]
    fn TestLocalMediaAndRecapApp() -> impl IntoElement {
        use ecclesia_tube_core::{AudioEqPreset, SubtitleStylePreset};

        let store = AppStore::new(true);
        store.apply_audio_eq_preset(AudioEqPreset::VoiceClarity);
        store.apply_subtitle_style_preset(SubtitleStylePreset::StreamingYellow);
        assert!(
            store
                .settings
                .with_untracked(|s| s.player.enhancements.equalizer.enabled)
        );
        assert_eq!(
            store
                .settings
                .with_untracked(|s| s.player.subtitle_style.text_color_hex.clone()),
            "#FFD84D"
        );
        store.switch_to_local_workspace();
        mount_shell(store)
    }

    #[test]
    fn headless_local_media_workspace_and_studio_presets_mount_cleanly() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<TestLocalMediaAndRecapApp>()))
            .map_err(|e| e.to_string())?;
        app.wait_for("Local Media Workspace")?;
        assert!(app.shows("Open Files..."));
        assert!(app.shows("Add Folder..."));
        assert!(app.shows("Year in Review"));
        Ok(())
    }

    #[component]
    fn TestYearRecapStoryApp() -> impl IntoElement {
        let store = AppStore::new(true);
        store.open_year_recap();
        mount_shell(store)
    }

    #[test]
    fn headless_year_recap_story_mounts_cleanly() -> Result<(), String> {
        let mut app = Headless::start(desktop_config(Root::of::<TestYearRecapStoryApp>()))
            .map_err(|e| e.to_string())?;
        app.wait_for("100% Private Local Recap")?;
        assert!(app.shows("Export HTML Poster"));
        Ok(())
    }
}
