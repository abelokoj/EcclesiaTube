//! Standalone resizable Settings OS window (plus reusable panel) with live search,
//! 11 categories, Live 6-Variant v4 App Icon Picker, 7 OKLCH themes + Custom Accents,
//! 7 tab bar styles, Precision Miter captions, Profiles management, Audio/Captions/Downloads/
//! External Players, Content Filters, Argon2id SQLite Parental Lock, Proxy/Tor probe,
//! Invidious/Piped Instance Manager, Signed Pack Installer, Multi-Format Import/Export &
//! Full ZIP Backup, Encrypted ECSP v1 CRDT Sync, Remappable Shortcuts Editor, and Update Checker.

use ecclesia_tube_core::{
    AppIconStyle, AutoplayPolicy, BackendPreference, CaptionBoxStyle, CaptionColorPolicy,
    CaptionGeometry, ChannelId, ControlBarPlacement, DEFAULT_APP_FONT_SIZE_PT,
    DEFAULT_SIDEBAR_WIDTH_PX, EnhancementBarControls, ExternalPlayerPreset, IconColorMode,
    LandingPage, LayoutDensity, MAX_APP_FONT_SIZE_PT, MAX_SIDEBAR_WIDTH_PX, MIN_APP_FONT_SIZE_PT,
    MIN_SIDEBAR_WIDTH_PX, MediaQuality, MiniPlayerCorner, MiniPlayerSize, PlayerEngineKind,
    ProfileId, ProxyInstanceProtocol, ProxyProtocol, ScreenshotDestination, ScreenshotFormat,
    ShortcutAction, ShortcutPreset, ShortcutScope, ShortsBehavior, SidebarChannelsLayout,
    SponsorAction, SponsorCategory, StreamFormatMode, SubtitleAlignX, SubtitleAlignY,
    SubtitleAssOverride, SubtitleBorderStyle, SubtitleStylePreset, SyncTransportKind, TabBarStyle,
    ThemeFamily, ThemeMode, UiLayoutStyle, VideoCodecPreference, VideoFilterPreset, ViewingMode,
    WatchedProgressMode, WheelAction, format_font_size_pt, parse_font_size_pt,
};
use ecclesia_tube_packs::{WhisperModelTier, inspect_whisper_pack};
use ecclesia_tube_platform::{
    list_installed_system_fonts, open_folder_in_shell, open_url_in_browser,
};
use ecclesia_tube_store::ExchangeFormat;
use nsh_base::{button, theme, tooltip};
use nsh_core::desktop::{
    TitleBarControls, TitleBarOptions, TitleBarStyle, WindowAttributes, WindowKind, WindowPosition,
};
use nsh_core::element::ImageSrc;
use nsh_core::element::desktop::{current_window, window as desktop_window};
use nsh_core::prelude::*;

use crate::app_icon::{preview_data_uri, refresh_open_window_icons};
use crate::shell::overlays::shortcut_action_label;
use crate::state::{AppStore, DataExportKind, SettingsCategory};
use crate::ui::components::{
    BadgeTone, ButtonVariant, ControlSize, PillState, ui_badge, ui_button, ui_input, ui_keycap,
    ui_pill_toggle, ui_section_header, ui_separator, ui_slider, ui_surface, ui_switch,
};
use crate::ui::i18n::{LocaleMeta, UiLocale, available_locales, layout_direction};
use crate::ui::icons::{IconId, icon_svg, ui_icon_monochrome_state};
use crate::ui::theme::{
    CINEMA_BACKDROP_PRESETS, CURATED_ACCENT_SWATCHES, PROFILE_BADGE_COLORS, adaptive_color_from_hex,
};

const REGION_PRESETS: [(&str, &str); 10] = [
    ("US", "US"),
    ("GB", "GB"),
    ("CA", "CA"),
    ("DE", "DE"),
    ("FR", "FR"),
    ("JP", "JP"),
    ("AU", "AU"),
    ("BR", "BR"),
    ("EG", "EG"),
    ("SA", "SA"),
];

const CONTENT_LANG_PRESETS: [(&str, &str); 8] = [
    ("English", "en"),
    ("Arabic", "ar"),
    ("Spanish", "es"),
    ("French", "fr"),
    ("German", "de"),
    ("Japanese", "ja"),
    ("Portuguese", "pt"),
    ("Korean", "ko"),
];

/// Hoisted `Copy` bundle of draft text/editing signals so typing inside any Settings `ui_input`
/// never loses focus when reactive views re-evaluate.
#[derive(Clone, Copy)]
struct SettingsDrafts {
    region: Signal<String>,
    rename_profile_id: Signal<Option<ProfileId>>,
    rename_profile_name: Signal<String>,
    accent_hex: Signal<String>,
    secondary_hex: Signal<String>,
    ext_player_path: Signal<String>,
    ext_player_args: Signal<String>,
    screenshot_dir: Signal<String>,
    downloads_dir: Signal<String>,
    downloads_template: Signal<String>,
    block_channel: Signal<String>,
    forbidden_keyword: Signal<String>,
    forbidden_regex: Signal<String>,
    min_duration: Signal<String>,
    max_duration: Signal<String>,
    allowed_video_id: Signal<String>,
    proxy_host: Signal<String>,
    proxy_port: Signal<String>,
    proxy_username: Signal<String>,
    proxy_password: Signal<String>,
    proxy_bypass: Signal<String>,
    instance_url: Signal<String>,
    fallback_instance: Signal<String>,
    sync_device: Signal<String>,
    sync_folder: Signal<String>,
    sync_webdav_url: Signal<String>,
    sync_webdav_user: Signal<String>,
    sync_lan_peer: Signal<String>,
    shortcut_filter: Signal<String>,
    shortcut_scope: Signal<ShortcutScope>,
    editing_shortcut: Signal<Option<ShortcutAction>>,
    shortcut_chord: Signal<String>,
}

impl SettingsDrafts {
    fn from_store(store: AppStore) -> Self {
        let s = store.settings.get_untracked();
        let active_instance_url = match s.proxy_instance_protocol {
            ProxyInstanceProtocol::Invidious => s.custom_proxy_instance_url.clone(),
            ProxyInstanceProtocol::Piped => s.piped_instance_url.clone(),
        }
        .unwrap_or_default();

        Self {
            region: signal(s.general.region.clone()),
            rename_profile_id: signal(None),
            rename_profile_name: signal(String::new()),
            accent_hex: signal(s.appearance.accent_color_hex.clone().unwrap_or_default()),
            secondary_hex: signal(
                s.appearance
                    .secondary_accent_hex
                    .clone()
                    .unwrap_or_default(),
            ),
            ext_player_path: signal(s.player.external_player_path.clone().unwrap_or_default()),
            ext_player_args: signal(s.player.external_player_args.join(" ")),
            screenshot_dir: signal(s.player.screenshot_folder_path.clone().unwrap_or_default()),
            downloads_dir: signal(s.downloads.default_output_dir.clone().unwrap_or_default()),
            downloads_template: signal(s.downloads.filename_template.clone()),
            block_channel: signal(String::new()),
            forbidden_keyword: signal(String::new()),
            forbidden_regex: signal(String::new()),
            min_duration: signal(
                s.distraction
                    .min_duration_secs
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            ),
            max_duration: signal(
                s.distraction
                    .max_duration_secs
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            ),
            allowed_video_id: signal(String::new()),
            proxy_host: signal(s.proxy.host.clone()),
            proxy_port: signal(s.proxy.port.to_string()),
            proxy_username: signal(s.proxy.username.clone().unwrap_or_default()),
            proxy_password: signal(s.proxy.password.clone().unwrap_or_default()),
            proxy_bypass: signal(s.proxy.bypass_hosts.join(", ")),
            instance_url: signal(active_instance_url),
            fallback_instance: signal(String::new()),
            sync_device: signal(s.sync.device_name.clone()),
            sync_folder: signal(s.sync.folder_path.clone().unwrap_or_default()),
            sync_webdav_url: signal(s.sync.webdav_url.clone().unwrap_or_default()),
            sync_webdav_user: signal(s.sync.webdav_username.clone().unwrap_or_default()),
            sync_lan_peer: signal(s.sync.lan_peer.clone().unwrap_or_default()),
            shortcut_filter: signal(String::new()),
            shortcut_scope: signal(ShortcutScope::Player),
            editing_shortcut: signal(None),
            shortcut_chord: signal(String::new()),
        }
    }
}

/// Renders the standalone resizable Settings OS window (`940x660` default, `760x520` min).
pub(crate) fn settings_window(store: AppStore) -> impl IntoElement {
    let mut tb = TitleBarOptions::default();
    tb.style = TitleBarStyle::Hidden;
    tb.controls = TitleBarControls::App;
    tb.height = Some(px(38.0));

    let mut attrs = WindowAttributes::default();
    attrs.title_bar = Some(tb);
    attrs.resizable = Some(true);
    attrs.min_size = Some(Some(size(px(760.0), px(520.0))));

    desktop_window()
        .id("ecclesia-settings")
        .kind(WindowKind::Normal)
        .title("Ecclesia Tube - Settings")
        .default_size(size(px(940.0), px(660.0)))
        .default_position(WindowPosition::Center)
        .attributes(attrs)
        .open(move || store.settings_window_open.get())
        .on_open_change(move |ev| {
            store.settings_window_open.set(ev.open);
        })
        .content(move || {
            refresh_open_window_icons();
            let icon_applied = std::rc::Rc::new(std::cell::Cell::new(false));
            effect(move || {
                if !icon_applied.get() && current_window().state().is_some() {
                    icon_applied.set(true);
                    refresh_open_window_icons();
                }
            });
            settings_panel_surface(store)
        })
}

/// Renders the complete Settings surface (usable both in the standalone OS window and headless checks).
pub(crate) fn settings_panel_surface(store: AppStore) -> impl IntoElement {
    let drafts = SettingsDrafts::from_store(store);
    let is_modern = computed(move || store.ui_layout_style() == UiLayoutStyle::CinemaModern);
    let active_icon = computed(move || store.settings.with(|s| s.appearance.app_icon));
    let settings_locked = computed(move || {
        store.settings.with(|s| s.parental.lock_settings_view)
            && store.parental_has_passphrase.get()
            && !store.parental_unlocked.get()
    });

    view()
        .flex_1()
        .w_full()
        .h_full()
        .text_color(move || theme().foreground)
        .direction(move || layout_direction(store.locale.get()))
        .child(dynamic(move || {
            if is_modern.get() {
                render_cinema_modern_settings_shell(store, drafts, active_icon, settings_locked)
                    .into_element()
            } else {
                render_classic_settings_shell(store, drafts, settings_locked).into_element()
            }
        }))
}

fn render_cinema_modern_settings_shell(
    store: AppStore,
    drafts: SettingsDrafts,
    active_icon: Memo<AppIconStyle>,
    settings_locked: Memo<bool>,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    view()
        .flex_1()
        .w_full()
        .h_full()
        .p_4()
        .gap_4()
        .bg(move || theme().muted)
        // Floating rounded studio header card
        .child(
            view()
                .w_full()
                .min_h(px(56.0))
                .px_4()
                .py_2()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .rounded_xl()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().card)
                .window_drag(true)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(
                            view()
                                .w(px(32.0))
                                .h(px(32.0))
                                .rounded_lg()
                                .items_center()
                                .justify_center()
                                .bg(move || theme().secondary)
                                .child(dynamic(move || {
                                    let style = active_icon.get();
                                    image(ImageSrc::from(SharedString::from(preview_data_uri(
                                        style,
                                    ))))
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .object_fit(ResizeMode::Contain)
                                })),
                        )
                        .child(
                            view()
                                .child(
                                    text(move || store.tr("settings.title"))
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(
                                    text("Ecclesia Tube")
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
                        .gap_2()
                        .window_drag(false)
                        .child(
                            ui_input(
                                store.settings_search,
                                "Search settings...".to_owned(),
                                |_| {},
                            )
                            .w(px(210.0))
                            .rounded_full(),
                        )
                        .child(render_style_quick_switcher(store))
                        .child(render_quick_locale_toggle(store))
                        .child(
                            button()
                                .accessibility_label("Close settings")
                                .on_press(move || store.settings_window_open.set(false))
                                .w(px(32.0))
                                .h(px(32.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(move || theme().secondary)
                                .hover(|s| {
                                    s.bg(move || {
                                        theme()
                                            .color("caption-close")
                                            .unwrap_or_else(|| theme().destructive)
                                    })
                                })
                                .child(icon_svg(
                                    IconId::WindowClose,
                                    palette_fn,
                                    "foreground",
                                    14.0,
                                )),
                        ),
                ),
        )
        // Floating two-column studio card grid: category nav card + scrollable content card
        .child(
            view()
                .flex_1()
                .flex_row()
                .gap_4()
                .overflow_hidden()
                .child(
                    view()
                        .w(px(214.0))
                        .h_full()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                        .overflow_hidden()
                        .child(
                            scroll()
                                .w_full()
                                .h_full()
                                .child(view().p_2().gap_1().children(
                                    SettingsCategory::ALL.into_iter().map(move |cat| {
                                        let is_cur = move || store.settings_category.get() == cat;
                                        button()
                                            .selected(is_cur)
                                            .on_press(move || store.open_settings(cat))
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .rounded_lg()
                                            .bg(move || {
                                                if is_cur() {
                                                    theme().primary.opacity(0.14)
                                                } else {
                                                    AdaptiveColor::TRANSPARENT
                                                }
                                            })
                                            .hover(move |s| {
                                                s.bg(move || {
                                                    if is_cur() {
                                                        theme().primary.opacity(0.18)
                                                    } else {
                                                        theme().secondary
                                                    }
                                                })
                                            })
                                            .focus_visible(|s| {
                                                s.outline(px(2.0))
                                                    .outline_color(move || theme().ring)
                                            })
                                            .child(ui_icon_monochrome_state(
                                                category_icon(cat),
                                                is_cur,
                                                palette_fn,
                                                "primary",
                                                "muted-foreground",
                                                16.0,
                                            ))
                                            .child(
                                                text(category_label(cat))
                                                    .flex_1()
                                                    .truncate()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || {
                                                        if is_cur() {
                                                            theme().primary
                                                        } else {
                                                            theme().card_foreground
                                                        }
                                                    }),
                                            )
                                    }),
                                )),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                        .overflow_hidden()
                        .child(render_settings_body(store, drafts, settings_locked)),
                ),
        )
}

fn render_classic_settings_shell(
    store: AppStore,
    drafts: SettingsDrafts,
    settings_locked: Memo<bool>,
) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    view()
        .flex_1()
        .w_full()
        .h_full()
        .bg(move || theme().background)
        // Custom classic Settings window title bar
        .child(
            view()
                .w_full()
                .min_h(px(42.0))
                .px_4()
                .py_1()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .bg(move || {
                    theme()
                        .color("tab-strip")
                        .unwrap_or_else(|| theme().sidebar)
                })
                .border_b_1()
                .border_color(move || theme().border)
                .window_drag(true)
                .child(
                    text(move || store.tr("settings.title"))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .window_drag(false)
                        .child(
                            ui_input(
                                store.settings_search,
                                "Search settings...".to_owned(),
                                |_| {},
                            )
                            .w(px(220.0)),
                        )
                        .child(render_style_quick_switcher(store))
                        .child(
                            button()
                                .accessibility_label("Close settings")
                                .on_press(move || store.settings_window_open.set(false))
                                .w(px(32.0))
                                .h(px(32.0))
                                .rounded_sm()
                                .items_center()
                                .justify_center()
                                .hover(|s| {
                                    s.bg(move || {
                                        theme()
                                            .color("caption-close")
                                            .unwrap_or_else(|| theme().destructive)
                                    })
                                })
                                .child(icon_svg(
                                    IconId::WindowClose,
                                    palette_fn,
                                    "foreground",
                                    15.0,
                                )),
                        ),
                ),
        )
        // Two-column layout: 210 px category rail + scrollable content pane
        .child(
            view()
                .flex_1()
                .flex_row()
                .overflow_hidden()
                .child(
                    scroll()
                        .w(px(210.0))
                        .h_full()
                        .bg(move || theme().sidebar)
                        .border_r_1()
                        .border_color(move || theme().sidebar_border)
                        .child(view().p_2().gap_1().children(
                            SettingsCategory::ALL.into_iter().map(move |cat| {
                                let is_cur = move || store.settings_category.get() == cat;
                                button()
                                    .selected(is_cur)
                                    .on_press(move || store.open_settings(cat))
                                    .flex_row()
                                    .items_center()
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .rounded(move || theme().radius)
                                    .bg(move || {
                                        if is_cur() {
                                            theme().sidebar_accent
                                        } else {
                                            AdaptiveColor::TRANSPARENT
                                        }
                                    })
                                    .hover(|s| s.bg(move || theme().sidebar_accent))
                                    .child(
                                        text(category_label(cat))
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || theme().sidebar_foreground),
                                    )
                            }),
                        )),
                )
                .child(render_settings_body(store, drafts, settings_locked)),
        )
}

fn render_settings_body(
    store: AppStore,
    drafts: SettingsDrafts,
    settings_locked: Memo<bool>,
) -> impl IntoElement {
    scroll()
        .flex_1()
        .h_full()
        .child(view().p_5().gap_4().child(dynamic(move || {
            let query = store.settings_search.get().trim().to_ascii_lowercase();
            if !query.is_empty() {
                return render_search_matches(store, &query).into_element();
            }
            let locked = settings_locked.get();
            let cat = store.settings_category.get();
            if locked && cat != SettingsCategory::Parental {
                return render_parental_section(store, drafts).into_element();
            }
            match cat {
                SettingsCategory::General => render_general_section(store, drafts).into_element(),
                SettingsCategory::Appearance => {
                    render_appearance_section(store, drafts).into_element()
                }
                SettingsCategory::Player => render_player_section(store, drafts).into_element(),
                SettingsCategory::Enrichment => render_enrichment_section(store).into_element(),
                SettingsCategory::DistractionFree => {
                    render_distraction_section(store, drafts).into_element()
                }
                SettingsCategory::Privacy => render_privacy_section(store).into_element(),
                SettingsCategory::Parental => render_parental_section(store, drafts).into_element(),
                SettingsCategory::Proxy => render_proxy_section(store, drafts).into_element(),
                SettingsCategory::Extraction => {
                    render_extraction_section(store, drafts).into_element()
                }
                SettingsCategory::Packs => render_packs_section(store).into_element(),
                SettingsCategory::DataAndAbout => {
                    render_data_about_section(store, drafts).into_element()
                }
            }
        })))
}

fn render_style_quick_switcher(store: AppStore) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .p(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .children(UiLayoutStyle::ALL.into_iter().map(move |style| {
            let is_cur = move || store.ui_layout_style() == style;
            button()
                .accessibility_label(SharedString::from(format!(
                    "Switch UI style to {}",
                    style.display_name()
                )))
                .selected(is_cur)
                .on_press(move || store.set_ui_layout_style(style))
                .px_3()
                .py(px(4.0))
                .rounded_full()
                .bg(move || {
                    if is_cur() {
                        theme().foreground
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .hover(move |s| {
                    s.bg(move || {
                        if is_cur() {
                            theme().foreground.opacity(0.9)
                        } else {
                            theme().accent
                        }
                    })
                })
                .focus_visible(|s| s.outline(px(2.0)).outline_color(move || theme().ring))
                .child(
                    text(style.display_name())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if is_cur() {
                                theme().background
                            } else {
                                theme().muted_foreground
                            }
                        }),
                )
        }))
}

fn render_quick_locale_toggle(store: AppStore) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .p(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().secondary)
        .children(
            [
                ("Auto", UiLocale::System),
                ("EN", UiLocale::English),
                ("AR", UiLocale::Arabic),
            ]
            .into_iter()
            .map(move |(code, loc)| {
                let is_cur = move || store.locale.get() == loc;
                button()
                    .accessibility_label(SharedString::from(format!("Switch language {code}")))
                    .selected(is_cur)
                    .on_press(move || store.set_ui_locale(loc))
                    .px_2()
                    .py(px(4.0))
                    .rounded_full()
                    .bg(move || {
                        if is_cur() {
                            theme().primary
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                    .hover(move |s| {
                        s.bg(move || {
                            if is_cur() {
                                theme().primary
                            } else {
                                theme().accent
                            }
                        })
                    })
                    .child(
                        text(code)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || {
                                if is_cur() {
                                    theme().primary_foreground
                                } else {
                                    theme().muted_foreground
                                }
                            }),
                    )
            }),
        )
        .child(dynamic(move || {
            let cur = store.locale.get();
            if cur == UiLocale::System || cur == UiLocale::English || cur == UiLocale::Arabic {
                return None;
            }
            let tag_upper = cur.tag().to_ascii_uppercase();
            let a11y = format!(
                "Active language {} (open language picker)",
                cur.native_label()
            );
            Some(
                button()
                    .accessibility_label(SharedString::from(a11y))
                    .selected(true)
                    .on_press(move || store.open_settings(SettingsCategory::General))
                    .px_2()
                    .py(px(4.0))
                    .rounded_full()
                    .bg(move || theme().primary)
                    .hover(move |s| s.bg(move || theme().primary.opacity(0.9)))
                    .child(
                        text(SharedString::from(tag_upper))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().primary_foreground),
                    ),
            )
        }))
}

fn category_icon(cat: SettingsCategory) -> IconId {
    match cat {
        SettingsCategory::General => IconId::Settings,
        SettingsCategory::Appearance => IconId::Palette,
        SettingsCategory::Player => IconId::Play,
        SettingsCategory::Enrichment => IconId::Shield,
        SettingsCategory::DistractionFree => IconId::FocusMode,
        SettingsCategory::Privacy => IconId::History,
        SettingsCategory::Parental => IconId::Lock,
        SettingsCategory::Proxy => IconId::Globe,
        SettingsCategory::Extraction => IconId::Explore,
        SettingsCategory::Packs => IconId::Package,
        SettingsCategory::DataAndAbout => IconId::Sync,
    }
}

fn category_label(cat: SettingsCategory) -> &'static str {
    match cat {
        SettingsCategory::General => "General & Profiles",
        SettingsCategory::Appearance => "Appearance & Icons",
        SettingsCategory::Player => "Player, Audio & Downloads",
        SettingsCategory::Enrichment => "SponsorBlock & DeArrow",
        SettingsCategory::DistractionFree => "Distraction-Free & Filters",
        SettingsCategory::Privacy => "Privacy & History",
        SettingsCategory::Parental => "Parental Lock",
        SettingsCategory::Proxy => "Proxy / Tor",
        SettingsCategory::Extraction => "Extraction & Instances",
        SettingsCategory::Packs => "Signed Packs",
        SettingsCategory::DataAndAbout => "Data, Sync & Shortcuts",
    }
}

fn render_search_matches(store: AppStore, query: &str) -> View {
    let entries: [(&str, &str, SettingsCategory); 11] = [
        (
            "Language, 56 Languages, Drop-In Locale Packs, External Locale, JSON Pack, Auto System, English, Arabic, RTL, Region, Country, Content Language, Landing Page, Profiles, Startup, Tray, Minimize, Vim Shortcuts",
            "General, Profiles & Localization",
            SettingsCategory::General,
        ),
        (
            "UI Layout Style, Cinema Modern, Classic Desktop, Floating Studio Cards, App Icon Picker, Sapphire, Gold Onyx, Ruby Pearl, Jade, Amethyst, Studio Cinema, Themes, OLED, Custom Accent, Secondary Color, Font, Font Family, System Font, Typography, Font Size, Text Size, Sidebar, Resize Sidebar, Sidebar Width, Channel Icons, Channels Grid, Grid Columns, UI Scale, Zoom, Density, Full-Width Watch, Comments Beside Video, Chapters Beside Video, Tab Bar Styles, Outlined, Precision Miter, Luminous Colors, Icon Size",
            "Appearance, Themes, Typography & App Icons",
            SettingsCategory::Appearance,
        ),
        (
            "Controls, Control Bar, Below Player, Inside Player, Center Control Bar, Cinema Mode, Cinema Preview, libmpv, Direct2D, Native, Fullscreen, Quality, Speed, Volume, Volume Boost, Bass, Limiter, Pitch Preservation, Audio Delay, Skip Silence, Audio Output Device, Video Filters, Warm Night, Cinema Contrast, Flip, Rotate, Cinema Dimming, Ambient Glow, Mouse Wheel, AV1, VP9, H.264, 30 fps, Shorts, Sticky Mini-Player, Autoplay Policy, Screenshot, PNG, JPEG, WebP, Clipboard, Loudness Normalization, A-B Loop, Captions, Font Scale, Opacity, Subtitle Studio, Bold, Italic, Shadow, Outline, Blur, Dual Subtitles, ASS Override, Font, External Player, VLC, mpv, IINA, MPC-BE, MPC-HC, PotPlayer, SMPlayer, Celluloid, Clapper, Haruna, Downloads, Concurrency, Filename Template",
            "Player, Audio, External Players & Downloads",
            SettingsCategory::Player,
        ),
        (
            "SponsorBlock, k-Anonymity, DeArrow, Return Dislike, Skip Toast, Whitelist, Minimum Segment",
            "Community Enrichment",
            SettingsCategory::Enrichment,
        ),
        (
            "Distraction-Free, Hide Views, Hide Comments, Hide Shorts, Blur Thumbnails, Calm Titles, Focus Mode, Content Filters, Blocked Channels, Forbidden Keywords, Regex Filters, Duration Bounds, Dismissed Videos",
            "Distraction-Free & Content Filters",
            SettingsCategory::DistractionFree,
        ),
        (
            "Watch History, Search History, Clear Data, Prune, Tracking Parameters, Zero Telemetry",
            "Privacy & Local Storage",
            SettingsCategory::Privacy,
        ),
        (
            "Parental Lock, Argon2id, Passphrase, Family-Friendly, Hide Search, Lock Settings, Lock Profiles, Hide Uploader Names, Allowed Video Whitelist, Cooldown",
            "Parental Controls",
            SettingsCategory::Parental,
        ),
        (
            "Proxy, Tor, SOCKS5h, HTTP, Port 9050, Host, Username, Password, Bypass Hosts, Test Proxy",
            "Native Rust Proxy / Tor",
            SettingsCategory::Proxy,
        ),
        (
            "rustypipe, Conditional RSS, ETag, Invidious, Piped, Custom Instance, Fallback, Latency Probe, Local First, Proxy First, RSS Only",
            "Extraction Router & Privacy Instances",
            SettingsCategory::Extraction,
        ),
        (
            "Ed25519 Signed Packs, Install, Uninstall, Rescan, libmpv pack, yt-dlp, FFmpeg, Offline Transcription, Whisper, Speech-to-Text, GGML, whisper-cli, Tiny, Base, Small, Medium, Large v3 Turbo, Fonts",
            "Optional Signed Runtime Packs",
            SettingsCategory::Packs,
        ),
        (
            "Import, Export, YouTube Export, Google Takeout, FreeShow, .project, .show, Full ZIP Backup, Restore, OPML 2.0, NDJSON Database, .db, Takeout CSV, Takeout JSON, Mobile Subscriptions JSON, Portable JSON, Search History JSON, Encrypted CRDT Sync, ECSP, WebDAV, LAN Peer, Local Folder, Sync Now, Keyboard Shortcuts, Remap, Vim Keymap, Conflicts, Update Checker, About, Diagnostics, Licenses",
            "Data, Sync, Shortcuts & About",
            SettingsCategory::DataAndAbout,
        ),
    ];

    let mut col = view().gap_3().child(ui_section_header(
        format!("Settings matching \"{query}\""),
        Some(SharedString::from(
            "Jump directly to any matching category.",
        )),
    ));

    let mut matched_any = false;
    for (keywords, title, cat) in entries {
        if keywords.to_ascii_lowercase().contains(query)
            || title.to_ascii_lowercase().contains(query)
        {
            matched_any = true;
            col = col.child(
                ui_surface()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_1()
                            .gap_1()
                            .child(
                                text(title)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().card_foreground),
                            )
                            .child(
                                text(keywords)
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            ),
                    )
                    .child(ui_button(
                        "Open",
                        ButtonVariant::Primary,
                        ControlSize::Sm,
                        move || {
                            store.settings_search.set(String::new());
                            store.open_settings(cat);
                        },
                    )),
            );
        }
    }

    if !matched_any {
        col = col.child(
            text("No matching settings found. Try searching for \"icon\", \"theme\", \"sponsorblock\", \"proxy\", \"sync\", or \"shortcuts\".")
                .text_sm()
                .text_color(move || theme().muted_foreground),
        );
    }
    col
}

fn setting_row(
    label: &'static str,
    description: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_4()
        .py_2()
        .child(
            view()
                .min_w(px(200.0))
                .flex_1()
                .gap_1()
                .child(
                    text(label)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text(description)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(view().max_w(px(420.0)).child(control))
}

fn render_general_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    let profile_mgmt_locked = move || {
        store.settings.with(|s| s.parental.lock_profile_management)
            && store.parental_has_passphrase.get()
            && !store.parental_unlocked.get()
    };

    view()
        .gap_4()
        .child(ui_section_header(
            "General, Profiles & Localization",
            Some(SharedString::from(
                "Language direction (live LTR/RTL), regional discovery, startup landing page, window/tray behavior, and local workspace profiles.",
            )),
        ))
        // Searchable 56+ Language Picker & Drop-In External Locale Packs Card
        .child(render_language_picker_card(store))
        // Regional Discovery & Content Language Card
        .child(
            ui_surface()
                .gap_2()
                .child(setting_row(
                    "Discovery Region (Country Code)",
                    "Two-letter ISO country code used for Explore Trending and regional metadata.",
                    view()
                        .gap_2()
                        .child(view().flex_row().flex_wrap().gap_1().children(
                            REGION_PRESETS.into_iter().map(move |(label, code)| {
                                ui_pill_toggle(
                                    label,
                                    move || {
                                        if store
                                            .settings
                                            .with(|s| s.general.region.eq_ignore_ascii_case(code))
                                        {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || {
                                        drafts.region.set(code.to_owned());
                                        store.update_settings(|s| {
                                            s.general.region = code.to_owned();
                                        });
                                        store.refresh_explore();
                                    },
                                )
                            }),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.region,
                                        "ISO code (e.g. US, GB, JP)...".to_owned(),
                                        move |val| {
                                            let code = val.trim().to_ascii_uppercase();
                                            if code.len() == 2 {
                                                store.update_settings(|s| s.general.region = code);
                                                store.refresh_explore();
                                            }
                                        },
                                    )
                                    .w(px(140.0)),
                                )
                                .child(ui_button(
                                    "Apply Region",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let code = drafts
                                            .region
                                            .get_untracked()
                                            .trim()
                                            .to_ascii_uppercase();
                                        if code.len() == 2 {
                                            store.update_settings(|s| s.general.region = code);
                                            store.refresh_explore();
                                        }
                                    },
                                )),
                        ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Content Language",
                    "Preferred language for remote video titles and metadata (independent of UI locale).",
                    view()
                        .gap_2()
                        .child(view().flex_row().flex_wrap().gap_1().children(
                            CONTENT_LANG_PRESETS.into_iter().map(move |(label, tag)| {
                                ui_pill_toggle(
                                    label,
                                    move || {
                                        if store.settings.with(|s| {
                                            s.general.content_language.eq_ignore_ascii_case(tag)
                                        }) {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || {
                                        store.update_settings(|s| {
                                            s.general.content_language = tag.to_owned();
                                        });
                                    },
                                )
                            }),
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.general.disable_auto_translated_titles)
                            },
                            "Prefer original untranslated creator titles",
                            move |on| {
                                store.update_settings(|s| {
                                    s.general.disable_auto_translated_titles = on;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Default Landing Page",
                    "Initial screen opened whenever Ecclesia Tube starts.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(landing_pill(
                            store,
                            "Subscriptions",
                            LandingPage::Subscriptions,
                        ))
                        .child(landing_pill(
                            store,
                            "Channels",
                            LandingPage::SubscribedChannels,
                        ))
                        .child(landing_pill(store, "Explore", LandingPage::Discovery))
                        .child(landing_pill(store, "Playlists", LandingPage::Playlists))
                        .child(landing_pill(store, "History", LandingPage::History))
                        .child(landing_pill(store, "Queue", LandingPage::WatchQueue))
                        .child(landing_pill(store, "Downloads", LandingPage::Downloads)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Window, Tray & Navigation Behavior",
                    "Configure system tray minimization, deep-link routing, search suggestions, and feed defaults.",
                    view()
                        .gap_2()
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.general.hide_to_tray_on_minimize)
                            },
                            "Hide to system tray on minimize",
                            move |on| {
                                store.update_settings(|s| s.general.hide_to_tray_on_minimize = on);
                            },
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.general.start_minimized),
                            "Start minimized in system tray",
                            move |on| {
                                store.update_settings(|s| s.general.start_minimized = on);
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.general.enable_search_suggestions)
                            },
                            "Enable opt-in omnibar autocomplete search suggestions",
                            move |on| {
                                store.update_settings(|s| {
                                    s.general.enable_search_suggestions = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.subscriptions.fetch_automatically_on_startup)
                            },
                            "Refresh subscription feeds automatically on startup",
                            move |on| {
                                store.update_settings(|s| {
                                    s.subscriptions.fetch_automatically_on_startup = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.subscriptions.confirm_before_unsubscribe)
                            },
                            "Ask confirmation before unsubscribing from channels",
                            move |on| {
                                store.update_settings(|s| {
                                    s.subscriptions.confirm_before_unsubscribe = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.subscriptions.show_new_since_last_visit_divider)
                            },
                            "Show 'New since last visit' divider in Subscriptions feed",
                            move |on| {
                                store.update_settings(|s| {
                                    s.subscriptions.show_new_since_last_visit_divider = on;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Watched Progress Persistence",
                    "Controls how resume timestamps are saved to your local library.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(progress_mode_pill(
                            store,
                            "Automatic",
                            WatchedProgressMode::Automatic,
                        ))
                        .child(progress_mode_pill(
                            store,
                            "Manual",
                            WatchedProgressMode::Manual,
                        ))
                        .child(progress_mode_pill(
                            store,
                            "Never",
                            WatchedProgressMode::Never,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Vim Navigation Preset",
                    "Activates h/j/k/l focus movement, gg/G jumps, and / search activation via ShortcutRegistry.",
                    ui_switch(
                        move || {
                            store
                                .settings
                                .with(|s| s.shortcuts.preset == ShortcutPreset::VimNavigation)
                        },
                        "Enable Vim keymap",
                        move |on| {
                            store.set_shortcut_preset(if on {
                                ShortcutPreset::VimNavigation
                            } else {
                                ShortcutPreset::DefaultDesktop
                            });
                        },
                    ),
                )),
        )
        // Workspace Profiles Management Card
        .child(
            ui_surface()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Workspace Profiles")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(when(profile_mgmt_locked, || {
                            ui_badge("Locked by Parental Controls", BadgeTone::Warning)
                        })),
                )
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.general.choose_profile_at_startup)
                    },
                    "Choose Profile at Startup (show workspace chooser on launch)",
                    move |on| {
                        store.update_settings(|s| s.general.choose_profile_at_startup = on);
                    },
                ))
                .child(when(
                    move || !profile_mgmt_locked(),
                    move || {
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                ui_input(
                                    store.new_profile_name,
                                    "Create new local profile...".to_owned(),
                                    move |_| store.create_profile(),
                                )
                                .flex_1(),
                            )
                            .child(ui_button(
                                "Create Profile",
                                ButtonVariant::Primary,
                                ControlSize::Sm,
                                move || store.create_profile(),
                            ))
                    },
                ))
                // Inline Rename Profile bar (outside dynamic so typing retains focus)
                .child(when(
                    move || {
                        drafts.rename_profile_id.with(Option::is_some) && !profile_mgmt_locked()
                    },
                    move || {
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .bg(move || theme().secondary)
                            .child(
                                ui_input(
                                    drafts.rename_profile_name,
                                    "New profile name...".to_owned(),
                                    move |_| {
                                        if let Some(pid) = drafts.rename_profile_id.get_untracked()
                                        {
                                            store.rename_profile(
                                                &pid,
                                                drafts.rename_profile_name.get_untracked(),
                                            );
                                            drafts.rename_profile_id.set(None);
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
                                    if let Some(pid) = drafts.rename_profile_id.get_untracked() {
                                        store.rename_profile(
                                            &pid,
                                            drafts.rename_profile_name.get_untracked(),
                                        );
                                        drafts.rename_profile_id.set(None);
                                    }
                                },
                            ))
                            .child(ui_button(
                                "Cancel",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || drafts.rename_profile_id.set(None),
                            ))
                    },
                ))
                // Profile rows with badge color picker, Rename, Switch, and Delete
                .child(dynamic(move || {
                    let active_id = store.active_profile_id.get();
                    let locked = profile_mgmt_locked();
                    let mut col = view().gap_2();
                    for prof in store.profiles.get() {
                        let pid_switch = prof.id.clone();
                        let pid_ren = prof.id.clone();
                        let pid_del = prof.id.clone();
                        let pname_ren = prof.name.clone();
                        let is_active = prof.id == active_id;
                        let badge_color = adaptive_color_from_hex(&prof.badge_color_hex, 1.0);

                        let mut color_row = view().flex_row().flex_wrap().items_center().gap_1();
                        if !locked {
                            for (label, swatch_hex) in PROFILE_BADGE_COLORS {
                                let pid_c = prof.id.clone();
                                let is_cur_color =
                                    prof.badge_color_hex.eq_ignore_ascii_case(swatch_hex);
                                color_row = color_row.child(
                                    button()
                                        .accessibility_label(SharedString::from(format!(
                                            "Profile color {label}"
                                        )))
                                        .on_press(move || {
                                            store.set_profile_color(&pid_c, swatch_hex.to_owned());
                                        })
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .rounded_full()
                                        .bg(adaptive_color_from_hex(swatch_hex, 1.0))
                                        .border_2()
                                        .border_color(move || {
                                            if is_cur_color {
                                                theme().foreground
                                            } else {
                                                AdaptiveColor::TRANSPARENT
                                            }
                                        }),
                                );
                            }
                        }

                        col = col.child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .p_3()
                                .rounded_md()
                                .border_1()
                                .border_color(move || {
                                    if is_active {
                                        theme().primary
                                    } else {
                                        theme().border
                                    }
                                })
                                .bg(move || theme().background)
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            view()
                                                .w(px(12.0))
                                                .h(px(12.0))
                                                .rounded_full()
                                                .bg(badge_color),
                                        )
                                        .child(
                                            text(prof.name)
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(is_active.then(|| {
                                            ui_badge("Active", BadgeTone::Primary)
                                        })),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .child(color_row)
                                        .child((!is_active).then(|| {
                                            ui_button(
                                                "Switch",
                                                ButtonVariant::Secondary,
                                                ControlSize::Xs,
                                                move || store.switch_profile(pid_switch.clone()),
                                            )
                                        }))
                                        .child((!locked && !prof.is_all_channels).then(|| {
                                            view()
                                                .flex_row()
                                                .gap_1()
                                                .child(ui_button(
                                                    "Rename",
                                                    ButtonVariant::Ghost,
                                                    ControlSize::Xs,
                                                    move || {
                                                        drafts
                                                            .rename_profile_name
                                                            .set(pname_ren.clone());
                                                        drafts
                                                            .rename_profile_id
                                                            .set(Some(pid_ren.clone()));
                                                    },
                                                ))
                                                .child(ui_button(
                                                    "Delete",
                                                    ButtonVariant::Danger,
                                                    ControlSize::Xs,
                                                    move || store.delete_profile(&pid_del),
                                                ))
                                        })),
                                ),
                        );
                    }
                    col
                })),
        )
}

fn render_appearance_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    view()
        .gap_4()
        .child(ui_section_header(
            "Appearance, Themes & Live App Icon Picker",
            Some(SharedString::from(
                "Switch live between Cinema Modern and Classic Desktop, customize OKLCH palettes, accents, live 6-variant v4 App Icons, 7 tab bar styles, Precision Miter captions, UI scale, and Watch layout.",
            )),
        ))
        // Prominent Live UI Layout Style Switcher (Cinema Modern Default vs Classic Desktop)
        .child(render_ui_style_picker_card(store))
        // Live 6-Variant v4 App Icon Picker (3x2 grid)
        .child(
            ui_surface()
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
                                    text("Application Icon (Live OS-Wide Swap)")
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(
                                    text("Updates title bar, Taskbar, Alt+Tab, System Tray, and Windows shortcuts immediately.")
                                        .text_xs()
                                        .text_color(move || theme().muted_foreground),
                                ),
                        )
                        .child(ui_switch(
                            move || store.sync_shell_shortcuts.get(),
                            "Sync Start Menu & Taskbar shortcuts",
                            move |on| store.sync_shell_shortcuts.set(on),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_3()
                        .children(AppIconStyle::ALL.into_iter().map(move |style| {
                            let is_active = move || {
                                store.settings.with(|s| s.appearance.app_icon == style)
                            };
                            button()
                                .accessibility_label(SharedString::from(style.label()))
                                .selected(is_active)
                                .on_press(move || store.set_app_icon(style))
                                .w(px(195.0))
                                .h(px(140.0))
                                .p_3()
                                .gap_2()
                                .items_center()
                                .justify_center()
                                .rounded_lg()
                                .border_1()
                                .border_color(move || {
                                    if is_active() {
                                        theme().primary
                                    } else {
                                        theme().border
                                    }
                                })
                                .bg(move || {
                                    if is_active() {
                                        theme().accent
                                    } else {
                                        theme().background
                                    }
                                })
                                .hover(|s| s.bg(move || theme().accent))
                                .focus_visible(|s| {
                                    s.outline(px(2.0)).outline_color(move || theme().ring)
                                })
                                .child(
                                    image(ImageSrc::from(SharedString::from(preview_data_uri(
                                        style,
                                    ))))
                                    .w(px(56.0))
                                    .h(px(56.0))
                                    .object_fit(ResizeMode::Contain),
                                )
                                .child(
                                    text(style.short_label())
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    view()
                                        .h(px(20.0))
                                        .items_center()
                                        .justify_center()
                                        .child(when(is_active, || {
                                            ui_badge("Active", BadgeTone::Primary)
                                        })),
                                )
                        })),
                ),
        )
        // Curated OKLCH Themes & Custom Accent Swatch/Hex Picker
        .child(
            ui_surface()
                .gap_3()
                .child(setting_row(
                    "Theme Polarity",
                    "Match system appearance or lock to Light / Dark polarity.",
                    view()
                        .flex_row()
                        .gap_1()
                        .child(theme_mode_pill(store, "System", ThemeMode::System))
                        .child(theme_mode_pill(store, "Light", ThemeMode::Light))
                        .child(theme_mode_pill(store, "Dark", ThemeMode::Dark)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "OKLCH Theme Family",
                    "All 9 themes are CI-verified >= WCAG AA (High Contrast >= AAA).",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(theme_fam_pill(store, "Studio Light", ThemeFamily::StudioLight))
                        .child(theme_fam_pill(store, "Cinema Dark", ThemeFamily::CinemaDark))
                        .child(theme_fam_pill(store, "Quiet Light", ThemeFamily::QuietLight))
                        .child(theme_fam_pill(store, "Quiet Dark", ThemeFamily::QuietDark))
                        .child(theme_fam_pill(store, "OLED Black", ThemeFamily::OledBlack))
                        .child(theme_fam_pill(store, "Warm Paper", ThemeFamily::WarmPaper))
                        .child(theme_fam_pill(store, "Midnight Slate", ThemeFamily::MidnightSlate))
                        .child(theme_fam_pill(
                            store,
                            "High Contrast Light",
                            ThemeFamily::HighContrastLight,
                        ))
                        .child(theme_fam_pill(
                            store,
                            "High Contrast Dark",
                            ThemeFamily::HighContrastDark,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Custom Primary Accent Color",
                    "Pick a curated swatch or enter any #RRGGBB hex to tint buttons, links, and active controls live.",
                    view()
                        .gap_2()
                        .child(view().flex_row().flex_wrap().items_center().gap_1().children(
                            CURATED_ACCENT_SWATCHES.into_iter().map(move |(label, hex)| {
                                let is_cur = move || {
                                    store.settings.with(|s| {
                                        s.appearance
                                            .accent_color_hex
                                            .as_deref()
                                            .is_some_and(|h| h.eq_ignore_ascii_case(hex))
                                    })
                                };
                                button()
                                    .accessibility_label(SharedString::from(format!(
                                        "Accent swatch {label}"
                                    )))
                                    .on_press(move || {
                                        drafts.accent_hex.set(hex.to_owned());
                                        store.set_custom_accent(Some(hex.to_owned()));
                                    })
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_full()
                                    .bg(adaptive_color_from_hex(hex, 1.0))
                                    .border_2()
                                    .border_color(move || {
                                        if is_cur() {
                                            theme().foreground
                                        } else {
                                            AdaptiveColor::TRANSPARENT
                                        }
                                    })
                            }),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.accent_hex,
                                        "#RRGGBB accent hex...".to_owned(),
                                        move |val| {
                                            let trimmed = val.trim().to_owned();
                                            store.set_custom_accent(
                                                (!trimmed.is_empty()).then_some(trimmed),
                                            );
                                        },
                                    )
                                    .w(px(140.0)),
                                )
                                .child(ui_button(
                                    "Apply",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let trimmed = drafts.accent_hex.get_untracked().trim().to_owned();
                                        store.set_custom_accent(
                                            (!trimmed.is_empty()).then_some(trimmed),
                                        );
                                    },
                                ))
                                .child(ui_button(
                                    "Reset",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || {
                                        drafts.accent_hex.set(String::new());
                                        store.set_custom_accent(None);
                                    },
                                )),
                        ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Custom Secondary Accent Color",
                    "Optional secondary highlight tint for badges, tabs, and supporting accents.",
                    view()
                        .gap_2()
                        .child(view().flex_row().flex_wrap().items_center().gap_1().children(
                            CURATED_ACCENT_SWATCHES.into_iter().map(move |(label, hex)| {
                                let is_cur = move || {
                                    store.settings.with(|s| {
                                        s.appearance
                                            .secondary_accent_hex
                                            .as_deref()
                                            .is_some_and(|h| h.eq_ignore_ascii_case(hex))
                                    })
                                };
                                button()
                                    .accessibility_label(SharedString::from(format!(
                                        "Secondary swatch {label}"
                                    )))
                                    .on_press(move || {
                                        drafts.secondary_hex.set(hex.to_owned());
                                        store.set_custom_secondary(Some(hex.to_owned()));
                                    })
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_full()
                                    .bg(adaptive_color_from_hex(hex, 1.0))
                                    .border_2()
                                    .border_color(move || {
                                        if is_cur() {
                                            theme().foreground
                                        } else {
                                            AdaptiveColor::TRANSPARENT
                                        }
                                    })
                            }),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.secondary_hex,
                                        "#RRGGBB secondary hex...".to_owned(),
                                        move |val| {
                                            let trimmed = val.trim().to_owned();
                                            store.set_custom_secondary(
                                                (!trimmed.is_empty()).then_some(trimmed),
                                            );
                                        },
                                    )
                                    .w(px(140.0)),
                                )
                                .child(ui_button(
                                    "Apply",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let trimmed =
                                            drafts.secondary_hex.get_untracked().trim().to_owned();
                                        store.set_custom_secondary(
                                            (!trimmed.is_empty()).then_some(trimmed),
                                        );
                                    },
                                ))
                                .child(ui_button(
                                    "Reset",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || {
                                        drafts.secondary_hex.set(String::new());
                                        store.set_custom_secondary(None);
                                    },
                                )),
                        ),
                )),
        )
        // App Typography (Any Installed System Font & Default Base Font Size)
        .child(render_typography_card(store))
        // Left Sidebar & Subscribed Channels Display
        .child(render_sidebar_channels_settings_card(store))
        // 7-Style Power Tab Bar & Caption Buttons
        .child(
            ui_surface()
                .gap_2()
                .child(setting_row(
                    "Title-Bar Tab Style (7 Styles)",
                    "Switch tab silhouettes live, including Outlined with compact 3.2 px top clearance.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(tab_style_pill(store, "Capsules", TabBarStyle::Capsules))
                        .child(tab_style_pill(store, "Elevated", TabBarStyle::Elevated))
                        .child(tab_style_pill(store, "Fluid", TabBarStyle::Fluid))
                        .child(tab_style_pill(store, "Outlined", TabBarStyle::Outlined))
                        .child(tab_style_pill(store, "Indigo Track", TabBarStyle::IndigoTrack))
                        .child(tab_style_pill(store, "Floating Light", TabBarStyle::FloatingLight))
                        .child(tab_style_pill(store, "Floating Dark", TabBarStyle::FloatingDark)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Tab Borders",
                    "Draw crisp outline borders around inactive and active workspace tabs.",
                    ui_switch(
                        move || store.settings.with(|s| s.appearance.tab_borders),
                        "Show tab borders",
                        move |on| store.set_tab_borders(on),
                    ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Caption Button Geometry",
                    "Precision Miter default with Windows 11 Snap Layouts support on Maximize.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(cap_geom_pill(
                            store,
                            "Precision Miter",
                            CaptionGeometry::PrecisionMiter,
                        ))
                        .child(cap_geom_pill(
                            store,
                            "Bold Precision",
                            CaptionGeometry::BoldPrecision,
                        ))
                        .child(cap_geom_pill(
                            store,
                            "Atelier Keycap",
                            CaptionGeometry::AtelierKeycap,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Caption Bounding Boxes",
                    "Optional bordered keycaps around Minimize, Maximize, and Close.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(cap_box_pill(store, "No Boxes", CaptionBoxStyle::NoBoxes))
                        .child(cap_box_pill(
                            store,
                            "Compact Boxed",
                            CaptionBoxStyle::CompactBoxed,
                        ))
                        .child(cap_box_pill(
                            store,
                            "Wide Boxed",
                            CaptionBoxStyle::WideBoxed,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Caption Color Policy",
                    "Controls Yellow Minimize, Light-Green Maximize, and Crimson Close coloring.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(cap_policy_pill(
                            store,
                            "Close Hover Only",
                            CaptionColorPolicy::CloseHoverOnly,
                        ))
                        .child(cap_policy_pill(
                            store,
                            "Color On Hover",
                            CaptionColorPolicy::ColorOnHover,
                        ))
                        .child(cap_policy_pill(
                            store,
                            "Always On",
                            CaptionColorPolicy::AlwaysOn,
                        ))
                        .child(cap_policy_pill(
                            store,
                            "Luminous Outlined",
                            CaptionColorPolicy::LuminousOutlined,
                        ))
                        .child(cap_policy_pill(
                            store,
                            "Pure Linework",
                            CaptionColorPolicy::PureLinework,
                        ))
                        .child(cap_policy_pill(
                            store,
                            "Frosted Tinted",
                            CaptionColorPolicy::FrostedTinted,
                        )),
                )),
        )
        // Pure-Vector SVG Icon System, UI Scale (50%-300%), Density & Watch Layout
        .child(
            ui_surface()
                .gap_2()
                .child(setting_row(
                    "UI Icon Color Mode",
                    "Neutral monochrome by default, or opt-in 8-tone Luminous Colors.",
                    view()
                        .flex_row()
                        .gap_1()
                        .child(ui_pill_toggle(
                            "Monochrome",
                            move || {
                                if store.current_icon_mode() == IconColorMode::Monochrome {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || store.set_icon_color_mode(IconColorMode::Monochrome),
                        ))
                        .child(ui_pill_toggle(
                            "Luminous Colors",
                            move || {
                                if store.current_icon_mode() == IconColorMode::LuminousColors {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || store.set_icon_color_mode(IconColorMode::LuminousColors),
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "SVG Icon Size (14-36 px)",
                    "Scales toolbar and rail vector icons continuously without bitmap blur.",
                    view()
                        .w(px(240.0))
                        .gap_1()
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "{} px",
                                    store.settings.with(|s| s.appearance.icon_size_px)
                                ))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || f64::from(store.settings.with(|s| s.appearance.icon_size_px)),
                            14.0,
                            36.0,
                            1.0,
                            "SVG Icon Size",
                            move |v| store.set_icon_size_px(v.round() as u16),
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "UI Scale (50%-300%)",
                    "Adjust global zoom scale (also accessible via Ctrl+ / Ctrl- / Ctrl+0).",
                    view()
                        .w(px(280.0))
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    text(move || {
                                        SharedString::from(format!(
                                            "{}%",
                                            store.settings.with(|s| s.appearance.ui_scale_percent)
                                        ))
                                    })
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().card_foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .gap_1()
                                        .child(ui_button(
                                            "-10%",
                                            ButtonVariant::Outline,
                                            ControlSize::Xs,
                                            move || store.adjust_ui_scale(-10),
                                        ))
                                        .child(ui_button(
                                            "100%",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.reset_ui_scale(),
                                        ))
                                        .child(ui_button(
                                            "+10%",
                                            ButtonVariant::Outline,
                                            ControlSize::Xs,
                                            move || store.adjust_ui_scale(10),
                                        )),
                                ),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(store.settings.with(|s| s.appearance.ui_scale_percent))
                            },
                            50.0,
                            300.0,
                            5.0,
                            "UI scale percent",
                            move |v| {
                                let clamped = (v.round() as u16).clamp(50, 300);
                                store.update_settings(|s| s.appearance.ui_scale_percent = clamped);
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Layout Density",
                    "Adjust control spacing between Compact, Comfortable, and Spacious presets.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(density_pill(store, "Compact", LayoutDensity::Compact))
                        .child(density_pill(
                            store,
                            "Comfortable",
                            LayoutDensity::Comfortable,
                        ))
                        .child(density_pill(store, "Spacious", LayoutDensity::Spacious)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Watch Page & Library Layout",
                    "Control full-width stage sizing, side-by-side comments/chapters, and badges.",
                    view()
                        .gap_2()
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.appearance.full_width_watch_layout)
                            },
                            "Full-Width Watch stage layout",
                            move |on| {
                                store.update_settings(|s| {
                                    s.appearance.full_width_watch_layout = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.appearance.comments_beside_video),
                            "Dock Comments beside video on wide windows",
                            move |on| {
                                store.update_settings(|s| s.appearance.comments_beside_video = on);
                            },
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.appearance.chapters_beside_video),
                            "Dock Chapters beside video",
                            move |on| {
                                store.update_settings(|s| s.appearance.chapters_beside_video = on);
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.appearance.show_playlist_membership_badge)
                            },
                            "Show Saved playlist badge on video cards",
                            move |on| {
                                store.update_settings(|s| {
                                    s.appearance.show_playlist_membership_badge = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.appearance.show_exact_watch_timestamps)
                            },
                            "Show exact calendar timestamps in Watch History",
                            move |on| {
                                store.update_settings(|s| {
                                    s.appearance.show_exact_watch_timestamps = on;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Reduce Motion",
                    "Suppresses non-essential scale and spring transitions.",
                    ui_switch(
                        move || store.settings.with(|s| s.appearance.reduce_motion),
                        "Prefer reduced motion",
                        move |on| store.update_settings(|s| s.appearance.reduce_motion = on),
                    ),
                )),
        )
}

fn render_player_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    let audio_langs: [(&str, Option<&str>); 7] = [
        ("Original", None),
        ("en", Some("en")),
        ("ar", Some("ar")),
        ("es", Some("es")),
        ("fr", Some("fr")),
        ("de", Some("de")),
        ("ja", Some("ja")),
    ];

    view()
        .gap_4()
        .child(ui_section_header(
            "Player, Audio, External Players & Downloads",
            Some(SharedString::from(
                "Zero-airspace pure-native libmpv Direct2D hardware playback, audio DSP, captions, all 10 external launchers, screenshots, and offline downloads.",
            )),
        ))
        .child(
            ui_surface()
                .gap_2()
                .child(setting_row(
                    "Playback Engine",
                    "100% native libmpv Direct2D video pipeline (zero browser subprocesses) or external desktop player.",
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap_1()
                                .child(engine_pill(
                                    store,
                                    "libmpv (Native)",
                                    PlayerEngineKind::Libmpv,
                                ))
                                .child(engine_pill(
                                    store,
                                    "External",
                                    PlayerEngineKind::External,
                                )),
                        )
                        .child(dynamic(move || {
                            let libmpv_path = store.packs.with(|packs| {
                                packs
                                    .iter()
                                    .find(|p| p.kind == ecclesia_tube_core::PackKind::LibmpvRuntime)
                                    .and_then(|p| p.discovered_path.clone())
                            });
                            if let Some(path) = libmpv_path {
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(ui_badge("libmpv Ready", BadgeTone::Success))
                                    .child(
                                        text(path)
                                            .selectable(true)
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    )
                                    .into_element()
                            } else {
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(ui_badge("libmpv-2.dll Not Found", BadgeTone::Warning))
                                    .child(ui_button(
                                        "Check Signed Packs",
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || store.settings_category.set(SettingsCategory::Packs),
                                    ))
                                    .into_element()
                            }
                        })),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Stream Format Mode",
                    "Adaptive DASH by default; switch to Progressive, Audio-Only, or HLS.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(format_pill(store, "Adaptive DASH", StreamFormatMode::AdaptiveDash))
                        .child(format_pill(store, "Progressive", StreamFormatMode::Progressive))
                        .child(format_pill(store, "Audio-Only", StreamFormatMode::AudioOnly))
                        .child(format_pill(store, "HLS", StreamFormatMode::Hls)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Default Resolution",
                    "Preferred ceiling when adaptive streams load.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(quality_pill(store, "Auto", MediaQuality::Auto))
                        .child(quality_pill(store, "720p", MediaQuality::P720))
                        .child(quality_pill(store, "1080p", MediaQuality::P1080))
                        .child(quality_pill(store, "1440p", MediaQuality::P1440))
                        .child(quality_pill(store, "2160p 4K", MediaQuality::P2160)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Default Viewing Mode",
                    "Standard sidebar stage or full-width Theater stage on open.",
                    view()
                        .flex_row()
                        .gap_1()
                        .child(view_mode_pill(store, "Standard", ViewingMode::Standard))
                        .child(view_mode_pill(store, "Theater", ViewingMode::Theatre)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Playback Toggles",
                    "Autoplay, captions, sleep inhibition, HDR tone mapping, and loudness normalization.",
                    view()
                        .gap_2()
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.autoplay_videos),
                            "Autoplay videos on open",
                            move |on| store.update_settings(|s| s.player.autoplay_videos = on),
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.autoplay_queue),
                            "Autoplay next item in Watch Queue",
                            move |on| store.update_settings(|s| s.player.autoplay_queue = on),
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.captions_by_default),
                            "Enable captions by default",
                            move |on| store.update_settings(|s| s.player.captions_by_default = on),
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.loudness_normalization),
                            "Real-time loudness normalization (-14 LUFS)",
                            move |on| {
                                store.update_settings(|s| s.player.loudness_normalization = on);
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.prevent_display_sleep_during_playback)
                            },
                            "Prevent OS display sleep during active playback",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.prevent_display_sleep_during_playback = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.disable_hdr_on_sdr_displays)
                            },
                            "Apply HDR-to-SDR tone mapping on SDR displays",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.disable_hdr_on_sdr_displays = on;
                                });
                            },
                        )),
                )),
        )
        // Audio DSP, Sync, Output Device & Caption Styling Card
        .child(
            ui_surface()
                .gap_2()
                .child(
                    text("Audio DSP, Output Device & Caption Appearance")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(setting_row(
                    "Pitch Preservation & Skip Silence",
                    "Preserve natural vocal pitch at high speeds and dynamically trim silent pauses in lectures.",
                    view()
                        .gap_2()
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.preserve_audio_pitch),
                            "Preserve audio pitch across playback speeds",
                            move |on| {
                                store.update_settings(|s| s.player.preserve_audio_pitch = on);
                            },
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.skip_silence),
                            "Skip silent pauses automatically (libmpv silenceremove)",
                            move |on| {
                                store.update_settings(|s| s.player.skip_silence = on);
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Audio Delay (ms)",
                    "Compensate Bluetooth headphone latency (-2000 ms to +2000 ms).",
                    view()
                        .w(px(260.0))
                        .gap_1()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(move || {
                                        let ms = store.settings.with(|s| s.player.audio_delay_ms);
                                        SharedString::from(format!("{ms:+} ms"))
                                    })
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground),
                                )
                                .child(ui_button(
                                    "Reset 0 ms",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || {
                                        store.update_settings(|s| s.player.audio_delay_ms = 0);
                                    },
                                )),
                        )
                        .child(ui_slider(
                            move || f64::from(store.settings.with(|s| s.player.audio_delay_ms)),
                            -2000.0,
                            2000.0,
                            25.0,
                            "Audio delay milliseconds",
                            move |v| {
                                let clamped = (v.round() as i32).clamp(-5000, 5000);
                                store.update_settings(|s| s.player.audio_delay_ms = clamped);
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Default Audio Language",
                    "Preferred audio track language (or creator's original track).",
                    view()
                        .gap_2()
                        .child(view().flex_row().flex_wrap().gap_1().children(
                            audio_langs.into_iter().map(move |(label, code)| {
                                ui_pill_toggle(
                                    label,
                                    move || {
                                        let matched = store.settings.with(|s| match code {
                                            None => s.player.default_audio_language.is_none(),
                                            Some(c) => s
                                                .player
                                                .default_audio_language
                                                .as_deref()
                                                .is_some_and(|cur| cur.eq_ignore_ascii_case(c)),
                                        });
                                        if matched {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || {
                                        store.update_settings(|s| {
                                            s.player.default_audio_language =
                                                code.map(str::to_owned);
                                        });
                                    },
                                )
                            }),
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.prefer_original_audio_track)
                            },
                            "Prefer creator's original audio track over auto-dubs",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.prefer_original_audio_track = on;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Audio Output Device",
                    "Select OS audio output device directly via libmpv without restarting.",
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(ui_button(
                                    "Refresh Devices",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || store.refresh_audio_output_devices(),
                                ))
                                .child(ui_button(
                                    "System Default",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || store.set_audio_output_device(None),
                                )),
                        )
                        .child(dynamic(move || {
                            let devices = store.audio_output_devices.get();
                            let active = store
                                .settings
                                .with(|s| s.player.audio_output_device.clone());
                            if devices.is_empty() {
                                return text(format!(
                                    "Active: {} (click Refresh Devices to enumerate)",
                                    active.as_deref().unwrap_or("System Default (auto)")
                                ))
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                                .into_element();
                            }
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for (dev_id, label) in devices {
                                let is_sel = match active.as_deref() {
                                    None => dev_id == "auto",
                                    Some(a) => a == dev_id,
                                };
                                let id_set = dev_id.clone();
                                row = row.child(ui_pill_toggle(
                                    SharedString::from(label),
                                    move || {
                                        if is_sel {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || store.set_audio_output_device(Some(id_set.clone())),
                                ));
                            }
                            row.into_element()
                        })),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Caption Font Scale & Background Opacity",
                    "Customize native libmpv subtitle legibility live (50%-300% scale, 0%-100% backdrop).",
                    view()
                        .w(px(260.0))
                        .gap_2()
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "Font scale: {}%",
                                    store.settings.with(|s| s.player.caption_font_scale_percent)
                                ))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(
                                    store.settings.with(|s| s.player.caption_font_scale_percent),
                                )
                            },
                            50.0,
                            300.0,
                            5.0,
                            "Caption font scale percent",
                            move |v| {
                                let pct = (v.round() as u16).clamp(50, 300);
                                store.update_settings(|s| {
                                    s.player.caption_font_scale_percent = pct;
                                });
                            },
                        ))
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "Background opacity: {}%",
                                    store.settings.with(|s| s.player.caption_background_opacity)
                                ))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(
                                    store.settings.with(|s| s.player.caption_background_opacity),
                                )
                            },
                            0.0,
                            100.0,
                            5.0,
                            "Caption background opacity",
                            move |v| {
                                let op = (v.round() as u8).clamp(0, 100);
                                store.update_settings(|s| {
                                    s.player.caption_background_opacity = op;
                                });
                            },
                        )),
                )),
        )
        // Full Live-Preview Subtitle Studio & Dual Subtitles
        .child(render_subtitle_studio_card(store))
        // All 10 External Media Player Presets + Custom Executable & CLI Args
        .child(
            ui_surface()
                .gap_2()
                .child(
                    text("External Media Players (All 10 Presets + Custom CLI)")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(setting_row(
                    "External Player Preset",
                    "Sanitized native process spawning preserving timestamp and playback rate.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(ext_pill(store, "mpv", ExternalPlayerPreset::Mpv))
                        .child(ext_pill(store, "VLC", ExternalPlayerPreset::Vlc))
                        .child(ext_pill(store, "IINA", ExternalPlayerPreset::Iina))
                        .child(ext_pill(store, "Celluloid", ExternalPlayerPreset::Celluloid))
                        .child(ext_pill(store, "SMPlayer", ExternalPlayerPreset::Smplayer))
                        .child(ext_pill(store, "MPC-BE", ExternalPlayerPreset::MpcBe))
                        .child(ext_pill(store, "MPC-HC", ExternalPlayerPreset::MpcHc))
                        .child(ext_pill(store, "PotPlayer", ExternalPlayerPreset::PotPlayer))
                        .child(ext_pill(store, "Clapper", ExternalPlayerPreset::Clapper))
                        .child(ext_pill(store, "Haruna", ExternalPlayerPreset::Haruna)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Custom Executable Path",
                    "Optional override binary path (leave blank to auto-detect on PATH).",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                drafts.ext_player_path,
                                "C:\\Program Files\\mpv\\mpv.exe".to_owned(),
                                move |val| {
                                    let trimmed = val.trim().to_owned();
                                    store.update_settings(|s| {
                                        s.player.external_player_path =
                                            (!trimmed.is_empty()).then_some(trimmed);
                                    });
                                },
                            )
                            .w(px(260.0)),
                        )
                        .child(ui_button(
                            "Save",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                let trimmed =
                                    drafts.ext_player_path.get_untracked().trim().to_owned();
                                store.update_settings(|s| {
                                    s.player.external_player_path =
                                        (!trimmed.is_empty()).then_some(trimmed);
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Extra CLI Arguments",
                    "Space-separated extra flags passed to the external player.",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                drafts.ext_player_args,
                                "--hwdec=auto --fs".to_owned(),
                                move |val| {
                                    let args: Vec<String> = val
                                        .split_whitespace()
                                        .map(str::to_owned)
                                        .collect();
                                    store.update_settings(|s| {
                                        s.player.external_player_args = args;
                                    });
                                },
                            )
                            .w(px(260.0)),
                        )
                        .child(ui_button(
                            "Save",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                let args: Vec<String> = drafts
                                    .ext_player_args
                                    .get_untracked()
                                    .split_whitespace()
                                    .map(str::to_owned)
                                    .collect();
                                store.update_settings(|s| s.player.external_player_args = args);
                            },
                        )),
                )),
        )
        // Player Enhancement Suite Card 1: Playback, Codecs & Autoplay
        .child(
            ui_surface()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Player Enhancements: Playback, Codecs & Autoplay")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(ui_button(
                            "Reset Enhancements",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.reset_player_enhancements(),
                        )),
                )
                .child(setting_row(
                    "Autoplay Policy",
                    "Control automatic playback in active and background Watch tabs.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(autoplay_pill(store, "Play Always", AutoplayPolicy::PlayAlways))
                        .child(autoplay_pill(
                            store,
                            "Pause Background",
                            AutoplayPolicy::PauseInBackgroundTabs,
                        ))
                        .child(autoplay_pill(
                            store,
                            "Prevent Autoplay",
                            AutoplayPolicy::PreventAutoplay,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Single Active Tab Playback",
                    "Automatically pause playback in other open tabs when starting a video.",
                    ui_switch(
                        move || {
                            store
                                .settings
                                .with(|s| s.player.enhancements.pause_other_tabs_on_play)
                        },
                        "Pause other tabs on play",
                        move |on| {
                            store.update_settings(|s| {
                                s.player.enhancements.pause_other_tabs_on_play = on;
                            });
                        },
                    ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Preferred Video Codec",
                    "Select preferred adaptive video codec family when streams offer multiple encodings.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(codec_pill(store, "Auto", VideoCodecPreference::Auto))
                        .child(codec_pill(store, "AV1", VideoCodecPreference::Av1))
                        .child(codec_pill(store, "VP9", VideoCodecPreference::Vp9))
                        .child(codec_pill(
                            store,
                            "H.264 (AVC)",
                            VideoCodecPreference::AvcH264,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Frame Rate Cap (30 fps)",
                    "Prefer <= 30 fps streams over 60 fps to conserve GPU and battery.",
                    ui_switch(
                        move || {
                            store
                                .settings
                                .with(|s| s.player.enhancements.disable_high_framerate)
                        },
                        "Disable 60 fps high framerate",
                        move |on| {
                            store.update_settings(|s| {
                                s.player.enhancements.disable_high_framerate = on;
                            });
                        },
                    ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Fullscreen Quality",
                    "Preferred video quality tier when entering fullscreen playback.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(fullscreen_quality_pill(store, "Auto", MediaQuality::Auto))
                        .child(fullscreen_quality_pill(store, "720p", MediaQuality::P720))
                        .child(fullscreen_quality_pill(store, "1080p", MediaQuality::P1080))
                        .child(fullscreen_quality_pill(store, "1440p", MediaQuality::P1440))
                        .child(fullscreen_quality_pill(store, "4K", MediaQuality::P2160)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Playlist Quality",
                    "Preferred video quality tier while watching playlists and queues.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(playlist_quality_pill(store, "Auto", MediaQuality::Auto))
                        .child(playlist_quality_pill(store, "720p", MediaQuality::P720))
                        .child(playlist_quality_pill(store, "1080p", MediaQuality::P1080))
                        .child(playlist_quality_pill(store, "1440p", MediaQuality::P1440))
                        .child(playlist_quality_pill(store, "4K", MediaQuality::P2160)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Shorts Handling",
                    "Redirect Shorts into the full Watch player with scrubbing, filters, and chapters.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(shorts_pill(store, "Show Normal", ShortsBehavior::ShowNormal))
                        .child(shorts_pill(
                            store,
                            "Watch Player",
                            ShortsBehavior::RedirectToWatchPlayer,
                        ))
                        .child(shorts_pill(
                            store,
                            "Hide Completely",
                            ShortsBehavior::HideCompletely,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Watch Page Defaults",
                    "Configure quick-action bar visibility, description expansion, and default loop.",
                    view()
                        .gap_2()
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.show_enhancement_bar)
                            },
                            "Show Watch Enhancement Bar",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.show_enhancement_bar = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.auto_expand_description)
                            },
                            "Auto-expand video description",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.auto_expand_description = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.loop_video_default)
                            },
                            "Loop videos continuously by default",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.loop_video_default = on;
                                });
                            },
                        )),
                )),
        )
        // Interactive Controls Customization Card (15 icon toggles + placement + centered expanded bar)
        .child(render_controls_customization_card(store))
        // Player Enhancement Suite Card 2: Mouse Wheel & Fine Speed
        .child(
            ui_surface()
                .gap_2()
                .child(
                    text("Player Enhancements: Mouse Wheel & Fine Speed")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(setting_row(
                    "Video Surface Mouse Wheel",
                    "Adjust volume, speed, or seek directly by scrolling over the video stage.",
                    ui_switch(
                        move || store.settings.with(|s| s.player.enhancements.wheel.enabled),
                        "Enable mouse wheel controls",
                        move |on| {
                            store.update_settings(|s| s.player.enhancements.wheel.enabled = on);
                        },
                    ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Primary Wheel Action",
                    "Default action performed when scrolling the mouse wheel over video.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(wheel_primary_pill(store, "Volume", WheelAction::Volume))
                        .child(wheel_primary_pill(
                            store,
                            "Speed",
                            WheelAction::PlaybackSpeed,
                        ))
                        .child(wheel_primary_pill(store, "Seek", WheelAction::Seek))
                        .child(wheel_primary_pill(store, "Disabled", WheelAction::Disabled)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Shift + Wheel Action",
                    "Secondary action performed when holding Shift while scrolling over video.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(wheel_shift_pill(store, "Volume", WheelAction::Volume))
                        .child(wheel_shift_pill(
                            store,
                            "Speed",
                            WheelAction::PlaybackSpeed,
                        ))
                        .child(wheel_shift_pill(store, "Seek", WheelAction::Seek))
                        .child(wheel_shift_pill(store, "Disabled", WheelAction::Disabled)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Wheel Volume Step & Fine Speed Step",
                    "Fine-grained increments for wheel volume notches (1-50%) and speed steppers (0.01-1.00x).",
                    view()
                        .w(px(240.0))
                        .gap_2()
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "Volume step: {}%",
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.wheel.volume_step_percent)
                                ))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.wheel.volume_step_percent),
                                )
                            },
                            1.0,
                            50.0,
                            1.0,
                            "Wheel volume step percent",
                            move |v| {
                                store.update_settings(|s| {
                                    s.player.enhancements.wheel.volume_step_percent =
                                        (v.round() as u8).clamp(1, 50);
                                });
                            },
                        ))
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "Fine speed step: {:.2}x",
                                    store.settings.with(|s| s.player.enhancements.speed_step)
                                ))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(store.settings.with(|s| s.player.enhancements.speed_step))
                            },
                            0.01,
                            1.0,
                            0.01,
                            "Fine playback speed step",
                            move |v| {
                                let clamped = (v as f32).clamp(0.01, 1.0);
                                store.update_settings(|s| {
                                    s.player.enhancements.speed_step = clamped;
                                    s.player.enhancements.wheel.speed_step = clamped;
                                });
                            },
                        )),
                )),
        )
        // Player Enhancement Suite Card 3: Audio Boost, Filters & Cinema Dimming
        .child(
            ui_surface()
                .gap_2()
                .child(
                    text("Player Enhancements: Audio Boost, Video Filters & Cinema Dimming")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(setting_row(
                    "Volume Booster (1x-10x) & Bass Boost",
                    "Native libmpv audio gain amplification, low-shelf bass boost (+0..12 dB), and anti-clipping limiter.",
                    view()
                        .w(px(240.0))
                        .gap_2()
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.audio.boost_enabled)
                            },
                            "Enable Volume Booster",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.audio.boost_enabled = on;
                                });
                            },
                        ))
                        .child(
                            text(move || {
                                let g = store
                                    .settings
                                    .with(|s| s.player.enhancements.audio.volume_boost);
                                SharedString::from(format!("Boost: {g:.1}x ({:.0}%)", g * 100.0))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.audio.volume_boost),
                                )
                            },
                            1.0,
                            10.0,
                            0.1,
                            "Volume boost gain",
                            move |v| {
                                let gain = (v as f32).clamp(1.0, 10.0);
                                store.update_settings(|s| {
                                    s.player.enhancements.audio.volume_boost = gain;
                                    if gain > 1.01 {
                                        s.player.enhancements.audio.boost_enabled = true;
                                    }
                                });
                            },
                        ))
                        .child(
                            text(move || {
                                let db = store
                                    .settings
                                    .with(|s| s.player.enhancements.audio.bass_boost_db);
                                SharedString::from(format!("Bass Boost: +{db:.1} dB"))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.enhancements.audio.bass_boost_db),
                                )
                            },
                            0.0,
                            12.0,
                            0.5,
                            "Bass boost decibels",
                            move |v| {
                                store.update_settings(|s| {
                                    s.player.enhancements.audio.bass_boost_db =
                                        (v as f32).clamp(0.0, 12.0);
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.audio.compressor_limiter)
                            },
                            "Dynamic compressor / limiter",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.audio.compressor_limiter = on;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Default Video Filter Preset",
                    "Real-time native libmpv video color grading presets applied live on Watch.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(filter_preset_pill(
                            store,
                            "Normal",
                            VideoFilterPreset::Normal,
                        ))
                        .child(filter_preset_pill(
                            store,
                            "Warm Night",
                            VideoFilterPreset::WarmNight,
                        ))
                        .child(filter_preset_pill(
                            store,
                            "Crisp Clarity",
                            VideoFilterPreset::CrispClarity,
                        ))
                        .child(filter_preset_pill(
                            store,
                            "Cinema Contrast",
                            VideoFilterPreset::CinemaContrast,
                        ))
                        .child(filter_preset_pill(
                            store,
                            "High Visibility",
                            VideoFilterPreset::HighVisibility,
                        ))
                        .child(filter_preset_pill(
                            store,
                            "Noir",
                            VideoFilterPreset::NoirMonochrome,
                        )),
                ))
                .child(ui_separator())
                .child(render_cinema_mode_block(store)),
        )
        // Player Enhancement Suite Card 4: Sticky Mini-Player & Screenshot Capture
        .child(
            ui_surface()
                .gap_2()
                .child(
                    text("Player Enhancements: Sticky Mini-Player & Screenshot Capture")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(setting_row(
                    "Scroll-Activated Mini-Player",
                    "Pin a compact 16:9 corner player while scrolling Watch description and comments.",
                    ui_switch(
                        move || {
                            store
                                .settings
                                .with(|s| s.player.enhancements.scroll_mini_player.enabled)
                        },
                        "Enable Sticky Mini-Player on scroll",
                        move |on| {
                            store.update_settings(|s| {
                                s.player.enhancements.scroll_mini_player.enabled = on;
                            });
                        },
                    ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Mini-Player Corner",
                    "Target viewport corner (automatically mirrored in Arabic RTL layout).",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(mini_corner_pill(
                            store,
                            "Bottom Right",
                            MiniPlayerCorner::BottomRight,
                        ))
                        .child(mini_corner_pill(
                            store,
                            "Bottom Left",
                            MiniPlayerCorner::BottomLeft,
                        ))
                        .child(mini_corner_pill(
                            store,
                            "Top Right",
                            MiniPlayerCorner::TopRight,
                        ))
                        .child(mini_corner_pill(
                            store,
                            "Top Left",
                            MiniPlayerCorner::TopLeft,
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Mini-Player Size",
                    "Exact 16:9 corner dimensions matching desktop density.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(mini_size_pill(store, "Small (320x180)", MiniPlayerSize::Small))
                        .child(mini_size_pill(
                            store,
                            "Medium (420x236)",
                            MiniPlayerSize::Medium,
                        ))
                        .child(mini_size_pill(store, "Large (520x292)", MiniPlayerSize::Large)),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Screenshot Format & Destination",
                    "Native PNG/JPEG/WebP frame capture saved to folder or copied directly as a native clipboard image.",
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap_1()
                                .child(screenshot_fmt_pill(store, "PNG", ScreenshotFormat::Png))
                                .child(screenshot_fmt_pill(store, "JPEG", ScreenshotFormat::Jpeg))
                                .child(screenshot_fmt_pill(store, "WebP", ScreenshotFormat::Webp)),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap_1()
                                .child(screenshot_dest_pill(
                                    store,
                                    "Default Folder",
                                    ScreenshotDestination::DefaultFolder,
                                ))
                                .child(screenshot_dest_pill(
                                    store,
                                    "Prompt Folder",
                                    ScreenshotDestination::PromptFolder,
                                ))
                                .child(screenshot_dest_pill(
                                    store,
                                    "Clipboard Image",
                                    ScreenshotDestination::Clipboard,
                                )),
                        )
                        .child(
                            view()
                                .w(px(240.0))
                                .gap_1()
                                .child(
                                    text(move || {
                                        SharedString::from(format!(
                                            "Encoder quality (JPEG/WebP): {}%",
                                            store.settings.with(|s| s.player.screenshot_quality)
                                        ))
                                    })
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground),
                                )
                                .child(ui_slider(
                                    move || {
                                        f64::from(
                                            store.settings.with(|s| s.player.screenshot_quality),
                                        )
                                    },
                                    10.0,
                                    100.0,
                                    1.0,
                                    "Screenshot quality",
                                    move |v| {
                                        let q = (v.round() as u8).clamp(10, 100);
                                        store.update_settings(|s| {
                                            s.player.screenshot_quality = q;
                                        });
                                    },
                                )),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.screenshot_dir,
                                        "Custom screenshot directory...".to_owned(),
                                        move |val| {
                                            let trimmed = val.trim().to_owned();
                                            store.update_settings(|s| {
                                                s.player.screenshot_folder_path =
                                                    (!trimmed.is_empty()).then_some(trimmed);
                                            });
                                        },
                                    )
                                    .w(px(240.0)),
                                )
                                .child(ui_button(
                                    "Save",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let trimmed = drafts
                                            .screenshot_dir
                                            .get_untracked()
                                            .trim()
                                            .to_owned();
                                        store.update_settings(|s| {
                                            s.player.screenshot_folder_path =
                                                (!trimmed.is_empty()).then_some(trimmed);
                                        });
                                    },
                                )),
                        )
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.screenshot_copy_to_clipboard)
                            },
                            "Also copy captured image to OS clipboard",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.screenshot_copy_to_clipboard = on;
                                });
                            },
                        )),
                )),
        )
        // Offline Downloads Settings Card
        .child(
            ui_surface()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Offline Downloads & Archiving")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(ui_button(
                            "Open Downloads Folder",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || store.open_downloads_folder(),
                        )),
                )
                .child(setting_row(
                    "Output Directory",
                    "Target directory for offline MP4, MKV, Opus, and caption downloads.",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                drafts.downloads_dir,
                                "Default: ~/Downloads/EcclesiaTube".to_owned(),
                                move |val| {
                                    let trimmed = val.trim().to_owned();
                                    store.update_settings(|s| {
                                        s.downloads.default_output_dir =
                                            (!trimmed.is_empty()).then_some(trimmed);
                                    });
                                },
                            )
                            .w(px(260.0)),
                        )
                        .child(ui_button(
                            "Save",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                let trimmed =
                                    drafts.downloads_dir.get_untracked().trim().to_owned();
                                store.update_settings(|s| {
                                    s.downloads.default_output_dir =
                                        (!trimmed.is_empty()).then_some(trimmed);
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Concurrent Downloads (1-4)",
                    "Maximum simultaneous resumable download workers.",
                    view().flex_row().gap_1().children(
                        [1u8, 2u8, 3u8, 4u8].into_iter().map(move |n| {
                            ui_pill_toggle(
                                SharedString::from(format!("{n}")),
                                move || {
                                    if store
                                        .settings
                                        .with(|s| s.downloads.max_concurrent_downloads == n)
                                    {
                                        PillState::Selected
                                    } else {
                                        PillState::Inactive
                                    }
                                },
                                move || {
                                    store.update_settings(|s| {
                                        s.downloads.max_concurrent_downloads = n;
                                    });
                                },
                            )
                        }),
                    ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Filename Template",
                    "Supported tokens: {channel}, {title}, {id}.",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                drafts.downloads_template,
                                "{channel} - {title} [{id}]".to_owned(),
                                move |val| {
                                    let trimmed = val.trim().to_owned();
                                    if !trimmed.is_empty() {
                                        store.update_settings(|s| {
                                            s.downloads.filename_template = trimmed;
                                        });
                                    }
                                },
                            )
                            .w(px(260.0)),
                        )
                        .child(ui_button(
                            "Save",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                let trimmed =
                                    drafts.downloads_template.get_untracked().trim().to_owned();
                                if !trimmed.is_empty() {
                                    store.update_settings(|s| {
                                        s.downloads.filename_template = trimmed;
                                    });
                                }
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Sidecar & Container Metadata",
                    "Save captions, chapters, and cover thumbnails alongside offline media.",
                    view()
                        .gap_2()
                        .child(ui_switch(
                            move || store.settings.with(|s| s.downloads.embed_subtitles),
                            "Download & embed subtitle tracks",
                            move |on| {
                                store.update_settings(|s| s.downloads.embed_subtitles = on);
                            },
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.downloads.embed_chapters),
                            "Embed video chapters",
                            move |on| {
                                store.update_settings(|s| s.downloads.embed_chapters = on);
                            },
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.downloads.embed_thumbnail),
                            "Save video thumbnail artwork",
                            move |on| {
                                store.update_settings(|s| s.downloads.embed_thumbnail = on);
                            },
                        )),
                )),
        )
}

fn render_enrichment_section(store: AppStore) -> impl IntoElement {
    view()
        .gap_4()
        .child(ui_section_header(
            "Community Enrichment (Opt-In Privacy-First)",
            Some(SharedString::from(
                "All third-party enrichment services default OFF. SponsorBlock uses 4-hex-character SHA-256 k-anonymity prefixes.",
            )),
        ))
        .child(
            ui_surface()
                .gap_2()
                .child(setting_row(
                    "SponsorBlock (k-Anonymity Prefix)",
                    "Never sends full video IDs; fetches prefix buckets and matches locally.",
                    ui_switch(
                        move || store.settings.with(|s| s.enrichment.sponsorblock_enabled),
                        "Enable SponsorBlock",
                        move |on| {
                            store.update_settings(|s| s.enrichment.sponsorblock_enabled = on);
                        },
                    ),
                ))
                .child(setting_row(
                    "Skip / Unskip Toast",
                    "Shows an immediate Unskip button over the stage whenever a segment is skipped.",
                    ui_switch(
                        move || store.settings.with(|s| s.enrichment.show_skip_toast),
                        "Show skip notification toast",
                        move |on| store.update_settings(|s| s.enrichment.show_skip_toast = on),
                    ),
                ))
                .child(setting_row(
                    "Minimum Segment Duration",
                    "Ignore SponsorBlock segments shorter than this threshold.",
                    view()
                        .w(px(240.0))
                        .gap_1()
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "{} ms",
                                    store
                                        .settings
                                        .with(|s| s.enrichment.sponsorblock_min_segment_ms)
                                ))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.enrichment.sponsorblock_min_segment_ms),
                                )
                            },
                            0.0,
                            10_000.0,
                            250.0,
                            "Minimum SponsorBlock segment milliseconds",
                            move |v| {
                                let ms = (v.round() as u32).clamp(0, 60_000);
                                store.update_settings(|s| {
                                    s.enrichment.sponsorblock_min_segment_ms = ms;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "DeArrow Clean Titles",
                    "Replaces clickbait titles on feed cards, search cards, and Watch view with one-click Original toggle.",
                    ui_switch(
                        move || store.settings.with(|s| s.enrichment.dearrow_titles_enabled),
                        "Enable DeArrow titles",
                        move |on| {
                            store.update_settings(|s| s.enrichment.dearrow_titles_enabled = on);
                        },
                    ),
                ))
                .child(setting_row(
                    "DeArrow Clean Thumbnails",
                    "Replaces sensational thumbnails with neutral frames on cards and Watch.",
                    ui_switch(
                        move || {
                            store
                                .settings
                                .with(|s| s.enrichment.dearrow_thumbnails_enabled)
                        },
                        "Enable DeArrow thumbnails",
                        move |on| {
                            store.update_settings(|s| {
                                s.enrichment.dearrow_thumbnails_enabled = on;
                            });
                        },
                    ),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Return Dislike Statistics (Opt-In)",
                    "Disabled by default; displays community like/dislike ratio on Watch when enabled.",
                    ui_switch(
                        move || store.settings.with(|s| s.enrichment.return_dislikes_enabled),
                        "Enable community dislike counts",
                        move |on| {
                            store.update_settings(|s| s.enrichment.return_dislikes_enabled = on);
                        },
                    ),
                )),
        )
        // Per-category SponsorBlock rules
        .child(
            ui_surface()
                .gap_2()
                .child(
                    text("SponsorBlock Per-Category Actions")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .children(SponsorCategory::ALL.into_iter().map(move |cat| {
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_1()
                        .child(
                            text(format!("{cat:?}"))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap_1()
                                .child(sb_action_pill(store, cat, "Auto Skip", SponsorAction::AutoSkip))
                                .child(sb_action_pill(
                                    store,
                                    cat,
                                    "Prompt",
                                    SponsorAction::PromptToSkip,
                                ))
                                .child(sb_action_pill(
                                    store,
                                    cat,
                                    "Seekbar",
                                    SponsorAction::ShowInSeekBar,
                                ))
                                .child(sb_action_pill(store, cat, "Mute", SponsorAction::MuteAudio))
                                .child(sb_action_pill(store, cat, "Ignore", SponsorAction::Ignore)),
                        )
                })),
        )
        // Whitelisted Channels excluded from SponsorBlock
        .child(dynamic(move || {
            let excluded = store
                .settings
                .with(|s| s.enrichment.excluded_channels.clone());
            (!excluded.is_empty()).then(|| {
                let mut row = view().flex_row().flex_wrap().gap_1();
                for cid in excluded {
                    let cid_rem = cid.clone();
                    row = row.child(ui_button(
                        SharedString::from(format!("{cid} x")),
                        ButtonVariant::Secondary,
                        ControlSize::Xs,
                        move || {
                            store.update_settings(|s| {
                                s.enrichment.excluded_channels.retain(|c| c != &cid_rem);
                            });
                        },
                    ));
                }
                ui_surface()
                    .gap_2()
                    .child(
                        text("SponsorBlock Excluded (Whitelisted) Channels")
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().card_foreground),
                    )
                    .child(row)
            })
        }))
}

fn render_distraction_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    view()
        .gap_4()
        .child(ui_section_header(
            "Distraction-Free Workspace Controls & Content Filters",
            Some(SharedString::from(
                "Fine-grained switches to quiet noisy counters and tabs, plus blocked channels, title keywords, regex rules, duration bounds, and dismissed videos.",
            )),
        ))
        // Content Filters Engine Card
        .child(
            ui_surface()
                .gap_3()
                .child(
                    text("Content Filters Engine")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                // Blocked Channels
                .child(setting_row(
                    "Blocked Channels",
                    "Hide specific channel IDs from all feeds, search results, and recommendations.",
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.block_channel,
                                        "Channel ID (UC...)".to_owned(),
                                        move |val| {
                                            if let Ok(cid) = ChannelId::try_new(val.trim()) {
                                                store.hide_channel(cid);
                                                drafts.block_channel.set(String::new());
                                            }
                                        },
                                    )
                                    .w(px(230.0)),
                                )
                                .child(ui_button(
                                    "Block Channel",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let raw = drafts.block_channel.get_untracked();
                                        if let Ok(cid) = ChannelId::try_new(raw.trim()) {
                                            store.hide_channel(cid);
                                            drafts.block_channel.set(String::new());
                                        }
                                    },
                                )),
                        )
                        .child(dynamic(move || {
                            let list = store
                                .settings
                                .with(|s| s.distraction.hidden_channels.clone());
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for cid in list {
                                let cid_rem = cid.clone();
                                row = row.child(ui_button(
                                    SharedString::from(format!("{cid} x")),
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || {
                                        store.update_settings(|s| {
                                            s.distraction
                                                .hidden_channels
                                                .retain(|c| !c.eq_ignore_ascii_case(&cid_rem));
                                        });
                                    },
                                ));
                            }
                            row
                        })),
                ))
                .child(ui_separator())
                // Forbidden Title Keywords
                .child(setting_row(
                    "Forbidden Title Keywords",
                    "Hide videos whose title matches any case-insensitive phrase.",
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.forbidden_keyword,
                                        "Keyword or phrase...".to_owned(),
                                        move |val| {
                                            store.add_forbidden_keyword(val.to_owned());
                                            drafts.forbidden_keyword.set(String::new());
                                        },
                                    )
                                    .w(px(230.0)),
                                )
                                .child(ui_button(
                                    "Add Keyword",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let kw = drafts.forbidden_keyword.get_untracked();
                                        store.add_forbidden_keyword(kw);
                                        drafts.forbidden_keyword.set(String::new());
                                    },
                                )),
                        )
                        .child(dynamic(move || {
                            let list = store
                                .settings
                                .with(|s| s.distraction.forbidden_title_terms.clone());
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for kw in list {
                                let kw_rem = kw.clone();
                                row = row.child(ui_button(
                                    SharedString::from(format!("{kw} x")),
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || store.remove_forbidden_keyword(&kw_rem),
                                ));
                            }
                            row
                        })),
                ))
                .child(ui_separator())
                // Regex Title Filters
                .child(setting_row(
                    "Forbidden Title Regex Filters",
                    "Case-insensitive Rust regular expressions validated live before saving.",
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.forbidden_regex,
                                        r"e.g. \b(reaction|spoiler)\b".to_owned(),
                                        move |val| {
                                            store.add_forbidden_regex(val.to_owned());
                                            drafts.forbidden_regex.set(String::new());
                                        },
                                    )
                                    .w(px(230.0)),
                                )
                                .child(ui_button(
                                    "Add Regex",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let pat = drafts.forbidden_regex.get_untracked();
                                        store.add_forbidden_regex(pat);
                                        drafts.forbidden_regex.set(String::new());
                                    },
                                )),
                        )
                        .child(dynamic(move || {
                            let list = store
                                .settings
                                .with(|s| s.distraction.forbidden_title_regexes.clone());
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for pat in list {
                                let pat_rem = pat.clone();
                                row = row.child(ui_button(
                                    SharedString::from(format!("/{pat}/ x")),
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || store.remove_forbidden_regex(&pat_rem),
                                ));
                            }
                            row
                        })),
                ))
                .child(ui_separator())
                // Min / Max Duration Bounds
                .child(setting_row(
                    "Min / Max Video Duration (seconds)",
                    "Filter out clips shorter than Min or longer than Max (leave blank for no bound).",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(drafts.min_duration, "Min sec".to_owned(), move |_| {
                                apply_duration_bounds(store, drafts);
                            })
                            .w(px(90.0)),
                        )
                        .child(
                            ui_input(drafts.max_duration, "Max sec".to_owned(), move |_| {
                                apply_duration_bounds(store, drafts);
                            })
                            .w(px(90.0)),
                        )
                        .child(ui_button(
                            "Apply Bounds",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || apply_duration_bounds(store, drafts),
                        ))
                        .child(ui_button(
                            "Clear Bounds",
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || {
                                drafts.min_duration.set(String::new());
                                drafts.max_duration.set(String::new());
                                store.update_settings(|s| {
                                    s.distraction.min_duration_secs = None;
                                    s.distraction.max_duration_secs = None;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                // Dismissed Videos
                .child(setting_row(
                    "Dismissed Videos (Not Interested)",
                    "Restore all individually hidden videos back into feeds and search results.",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(ui_badge(
                            move || {
                                let n = store
                                    .settings
                                    .with(|s| s.distraction.dismissed_video_ids.len());
                                SharedString::from(format!("{n} dismissed"))
                            },
                            BadgeTone::Neutral,
                        ))
                        .child(ui_button(
                            "Clear Dismissed Videos",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.clear_dismissed_videos(),
                        )),
                )),
        )
        // Granular 36+ Distraction-Free toggles
        .child(
            ui_surface()
                .gap_2()
                .child(ui_switch(
                    move || store.focus_mode.get(),
                    "Focus Mode (instantly hides recommendations, comments, and live chat)",
                    move |_| store.toggle_focus_mode(),
                ))
                .child(ui_separator())
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_view_counts),
                    "Hide view counts",
                    move |on| store.update_settings(|s| s.distraction.hide_view_counts = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_subscriber_counts),
                    "Hide channel subscriber counts",
                    move |on| store.update_settings(|s| s.distraction.hide_subscriber_counts = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_like_counts),
                    "Hide like and dislike counts",
                    move |on| store.update_settings(|s| s.distraction.hide_like_counts = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_sharing_actions),
                    "Hide sharing actions",
                    move |on| store.update_settings(|s| s.distraction.hide_sharing_actions = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_watched_in_feeds),
                    "Hide watched videos from subscription feeds",
                    move |on| store.update_settings(|s| s.distraction.hide_watched_in_feeds = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_live_streams),
                    "Hide live streams from feeds",
                    move |on| store.update_settings(|s| s.distraction.hide_live_streams = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_upcoming_premieres),
                    "Hide upcoming premieres",
                    move |on| store.update_settings(|s| s.distraction.hide_upcoming_premieres = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.calm_titles),
                    "Calm shouted all-caps titles and repeated exclamation marks",
                    move |on| store.update_settings(|s| s.distraction.calm_titles = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_comments),
                    "Hide comments on Watch page",
                    move |on| store.update_settings(|s| s.distraction.hide_comments = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_live_chat),
                    "Hide live chat drawer",
                    move |on| store.update_settings(|s| s.distraction.hide_live_chat = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_recommendations),
                    "Hide Up Next recommendations",
                    move |on| store.update_settings(|s| s.distraction.hide_recommendations = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_chapters),
                    "Hide chapters panel",
                    move |on| store.update_settings(|s| s.distraction.hide_chapters = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_description),
                    "Hide video description",
                    move |on| store.update_settings(|s| s.distraction.hide_description = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_shorts),
                    "Hide Shorts tabs and shelves",
                    move |on| store.update_settings(|s| s.distraction.hide_shorts = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_discovery),
                    "Hide Explore / Discovery from sidebar",
                    move |on| store.update_settings(|s| s.distraction.hide_discovery = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.blur_thumbnails),
                    "Blur video thumbnails",
                    move |on| store.update_settings(|s| s.distraction.blur_thumbnails = on),
                ))
                .child(ui_separator())
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_popular_in_sidebar),
                    "Hide Popular in sidebar",
                    move |on| store.update_settings(|s| s.distraction.hide_popular_in_sidebar = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_playlists_in_sidebar),
                    "Hide Playlists in sidebar",
                    move |on| {
                        store.update_settings(|s| s.distraction.hide_playlists_in_sidebar = on);
                    },
                ))
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.distraction.hide_active_subscriptions_in_sidebar)
                    },
                    "Hide active subscriptions list in sidebar",
                    move |on| {
                        store.update_settings(|s| {
                            s.distraction.hide_active_subscriptions_in_sidebar = on;
                        });
                    },
                ))
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.distraction.hide_subscriptions_videos_tab)
                    },
                    "Hide Subscriptions Videos tab",
                    move |on| {
                        store.update_settings(|s| {
                            s.distraction.hide_subscriptions_videos_tab = on;
                        });
                    },
                ))
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.distraction.hide_subscriptions_shorts_tab)
                    },
                    "Hide Subscriptions Shorts tab",
                    move |on| {
                        store.update_settings(|s| {
                            s.distraction.hide_subscriptions_shorts_tab = on;
                        });
                    },
                ))
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.distraction.hide_subscriptions_live_tab)
                    },
                    "Hide Subscriptions Live tab",
                    move |on| {
                        store.update_settings(|s| {
                            s.distraction.hide_subscriptions_live_tab = on;
                        });
                    },
                ))
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.distraction.hide_subscriptions_posts_tab)
                    },
                    "Hide Subscriptions Posts tab",
                    move |on| {
                        store.update_settings(|s| {
                            s.distraction.hide_subscriptions_posts_tab = on;
                        });
                    },
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_home_tab),
                    "Hide Channel Home tab",
                    move |on| store.update_settings(|s| s.distraction.hide_channel_home_tab = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_shorts_tab),
                    "Hide Channel Shorts tab",
                    move |on| store.update_settings(|s| s.distraction.hide_channel_shorts_tab = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_playlists_tab),
                    "Hide Channel Playlists tab",
                    move |on| {
                        store.update_settings(|s| s.distraction.hide_channel_playlists_tab = on);
                    },
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_podcasts_tab),
                    "Hide Channel Podcasts tab",
                    move |on| {
                        store.update_settings(|s| s.distraction.hide_channel_podcasts_tab = on);
                    },
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_shows_tab),
                    "Hide Channel Shows tab",
                    move |on| store.update_settings(|s| s.distraction.hide_channel_shows_tab = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_posts_tab),
                    "Hide Channel Posts tab",
                    move |on| store.update_settings(|s| s.distraction.hide_channel_posts_tab = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_releases_tab),
                    "Hide Channel Releases tab",
                    move |on| {
                        store.update_settings(|s| s.distraction.hide_channel_releases_tab = on);
                    },
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_channel_courses_tab),
                    "Hide Channel Courses tab",
                    move |on| {
                        store.update_settings(|s| s.distraction.hide_channel_courses_tab = on);
                    },
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_featured_channels),
                    "Hide Featured Channels shelf",
                    move |on| store.update_settings(|s| s.distraction.hide_featured_channels = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_comment_likes),
                    "Hide comment like counts",
                    move |on| store.update_settings(|s| s.distraction.hide_comment_likes = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_comment_avatars),
                    "Hide comment author avatars",
                    move |on| store.update_settings(|s| s.distraction.hide_comment_avatars = on),
                ))
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.distraction.hide_unsubscribed_recommendations)
                    },
                    "Hide recommendations from unsubscribed channels",
                    move |on| {
                        store.update_settings(|s| {
                            s.distraction.hide_unsubscribed_recommendations = on;
                        });
                    },
                ))
                .child(ui_switch(
                    move || {
                        store
                            .settings
                            .with(|s| s.distraction.hide_external_platform_links)
                    },
                    "Hide external platform links on cards and About",
                    move |on| {
                        store.update_settings(|s| {
                            s.distraction.hide_external_platform_links = on;
                        });
                    },
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_members_only),
                    "Hide members-only videos",
                    move |on| store.update_settings(|s| s.distraction.hide_members_only = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.distraction.hide_ai_generated_content),
                    "Hide synthetic-disclosure videos",
                    move |on| {
                        store.update_settings(|s| s.distraction.hide_ai_generated_content = on);
                    },
                )),
        )
}

fn apply_duration_bounds(store: AppStore, drafts: SettingsDrafts) {
    let min_val = drafts
        .min_duration
        .get_untracked()
        .trim()
        .parse::<u64>()
        .ok();
    let max_val = drafts
        .max_duration
        .get_untracked()
        .trim()
        .parse::<u64>()
        .ok();
    store.update_settings(|s| {
        s.distraction.min_duration_secs = min_val;
        s.distraction.max_duration_secs = max_val;
    });
}

fn render_privacy_section(store: AppStore) -> impl IntoElement {
    view()
        .gap_4()
        .child(ui_section_header(
            "Privacy & Local Storage",
            Some(SharedString::from(
                "Zero telemetry, zero accounts, zero cloud trackers. All data lives locally in SQLite WAL.",
            )),
        ))
        .child(
            ui_surface()
                .gap_3()
                .child(ui_switch(
                    move || store.settings.with(|s| s.remember_history),
                    "Record local Watch History",
                    move |on| store.update_settings(|s| s.remember_history = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.remember_search_history),
                    "Record local Search History",
                    move |on| store.update_settings(|s| s.remember_search_history = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.privacy.strip_tracking_query_params),
                    "Strip tracking query parameters (utm_*, si, pp, feature) from shared/opened URLs",
                    move |on| {
                        store.update_settings(|s| s.privacy.strip_tracking_query_params = on);
                    },
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Watched Completion Threshold",
                    "Percentage watched before a video counts as completed in analytics and playlist cleanup.",
                    view()
                        .w(px(240.0))
                        .gap_1()
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "{}%",
                                    store.settings.with(|s| s.privacy.watched_completion_percent)
                                ))
                            })
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_slider(
                            move || {
                                f64::from(
                                    store.settings.with(|s| s.privacy.watched_completion_percent),
                                )
                            },
                            50.0,
                            100.0,
                            5.0,
                            "Watched completion percent",
                            move |v| {
                                let pct = (v.round() as u8).clamp(1, 100);
                                store.update_settings(|s| {
                                    s.privacy.watched_completion_percent = pct;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_2()
                        .child(ui_button(
                            "Prune History > 30 Days",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || store.prune_history_older_than_days(30),
                        ))
                        .child(ui_button(
                            "Prune History > 90 Days",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || store.prune_history_older_than_days(90),
                        ))
                        .child(ui_button(
                            "Clear Watch History",
                            ButtonVariant::Danger,
                            ControlSize::Sm,
                            move || store.clear_watch_history(),
                        ))
                        .child(ui_button(
                            "Clear Search History",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || store.clear_search_history(),
                        )),
                ),
        )
}

fn render_parental_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    view()
        .gap_4()
        .child(ui_section_header(
            "Parental Lock (SQLite Argon2id Passphrase)",
            Some(SharedString::from(
                "Salted Argon2id PHC passphrase hash persisted in SQLite with exponential lockout cooldown and stripped from all exports.",
            )),
        ))
        .child(
            ui_surface()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                store.parental_passphrase_draft,
                                "Enter parental passphrase...".to_owned(),
                                move |_| {
                                    let has_lock = store.parental_has_passphrase.get_untracked();
                                    if has_lock && !store.parental_unlocked.get_untracked() {
                                        store.unlock_parental_controls();
                                    } else {
                                        store.set_parental_passphrase();
                                    }
                                },
                            )
                            .masked(true)
                            .w(px(260.0)),
                        )
                        .child(dynamic(move || {
                            let has_lock = store.parental_has_passphrase.get();
                            let unlocked = store.parental_unlocked.get();
                            if has_lock && !unlocked {
                                ui_button(
                                    "Unlock",
                                    ButtonVariant::Primary,
                                    ControlSize::Md,
                                    move || store.unlock_parental_controls(),
                                )
                                .into_element()
                            } else {
                                view()
                                    .flex_row()
                                    .gap_2()
                                    .child(ui_button(
                                        "Set & Lock",
                                        ButtonVariant::Primary,
                                        ControlSize::Md,
                                        move || store.set_parental_passphrase(),
                                    ))
                                    .child(has_lock.then(|| {
                                        ui_button(
                                            "Remove Lock",
                                            ButtonVariant::Danger,
                                            ControlSize::Md,
                                            move || store.clear_parental_lock(),
                                        )
                                    }))
                                    .into_element()
                            }
                        })),
                )
                .child(dynamic(move || {
                    let cd = store.parental_cooldown_secs.get();
                    (cd > 0).then(|| {
                        ui_badge(
                            format!("Lockout cooldown active: {cd}s remaining"),
                            BadgeTone::Danger,
                        )
                    })
                }))
                .child(dynamic(move || {
                    store.parental_status.get().map(|msg| {
                        text(msg)
                            .text_xs()
                            .text_color(move || theme().primary)
                    })
                }))
                .child(ui_separator())
                .child(when(
                    move || store.parental_unlocked.get(),
                    move || {
                        view()
                            .gap_2()
                            .child(ui_switch(
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.parental.family_friendly_only)
                                },
                                "Enforce family-safe search filtering",
                                move |on| {
                                    store.update_settings(|s| s.parental.family_friendly_only = on);
                                },
                            ))
                            .child(ui_switch(
                                move || store.settings.with(|s| s.parental.lock_settings_view),
                                "Lock Settings sections behind parental passphrase",
                                move |on| {
                                    store.update_settings(|s| s.parental.lock_settings_view = on);
                                },
                            ))
                            .child(ui_switch(
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.parental.lock_profile_management)
                                },
                                "Lock Profile and Folder management behind parental passphrase",
                                move |on| {
                                    store.update_settings(|s| {
                                        s.parental.lock_profile_management = on;
                                    });
                                },
                            ))
                            .child(ui_switch(
                                move || store.settings.with(|s| s.parental.hide_uploader_names),
                                "Hide uploader channel names across cards and Watch headers",
                                move |on| {
                                    store.update_settings(|s| s.parental.hide_uploader_names = on);
                                },
                            ))
                            .child(ui_switch(
                                move || store.settings.with(|s| s.parental.hide_search_bar),
                                "Hide global search bar",
                                move |on| {
                                    store.update_settings(|s| s.parental.hide_search_bar = on);
                                },
                            ))
                            .child(ui_switch(
                                move || {
                                    store
                                        .settings
                                        .with(|s| s.parental.hide_unsubscribe_button)
                                },
                                "Hide unsubscribe buttons",
                                move |on| {
                                    store.update_settings(|s| {
                                        s.parental.hide_unsubscribe_button = on;
                                    });
                                },
                            ))
                            .child(ui_switch(
                                move || store.settings.with(|s| s.parental.disable_channel_links),
                                "Disable navigating to channel pages",
                                move |on| {
                                    store.update_settings(|s| {
                                        s.parental.disable_channel_links = on;
                                    });
                                },
                            ))
                            .child(ui_separator())
                            .child(setting_row(
                                "Allowed Video Whitelist",
                                "When non-empty and Parental Lock is locked, only these video IDs can play.",
                                view()
                                    .gap_2()
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                ui_input(
                                                    drafts.allowed_video_id,
                                                    "Video ID (11 chars)...".to_owned(),
                                                    move |val| {
                                                        let id = val.trim().to_owned();
                                                        if !id.is_empty() {
                                                            store.update_settings(|s| {
                                                                if !s
                                                                    .parental
                                                                    .allowed_video_ids
                                                                    .contains(&id)
                                                                {
                                                                    s.parental
                                                                        .allowed_video_ids
                                                                        .push(id);
                                                                }
                                                            });
                                                            drafts
                                                                .allowed_video_id
                                                                .set(String::new());
                                                        }
                                                    },
                                                )
                                                .w(px(200.0)),
                                            )
                                            .child(ui_button(
                                                "Allow Video",
                                                ButtonVariant::Secondary,
                                                ControlSize::Xs,
                                                move || {
                                                    let id = drafts
                                                        .allowed_video_id
                                                        .get_untracked()
                                                        .trim()
                                                        .to_owned();
                                                    if !id.is_empty() {
                                                        store.update_settings(|s| {
                                                            if !s
                                                                .parental
                                                                .allowed_video_ids
                                                                .contains(&id)
                                                            {
                                                                s.parental
                                                                    .allowed_video_ids
                                                                    .push(id);
                                                            }
                                                        });
                                                        drafts.allowed_video_id.set(String::new());
                                                    }
                                                },
                                            )),
                                    )
                                    .child(dynamic(move || {
                                        let ids = store
                                            .settings
                                            .with(|s| s.parental.allowed_video_ids.clone());
                                        let mut row = view().flex_row().flex_wrap().gap_1();
                                        for id in ids {
                                            let id_rem = id.clone();
                                            row = row.child(ui_button(
                                                SharedString::from(format!("{id} x")),
                                                ButtonVariant::Outline,
                                                ControlSize::Xs,
                                                move || {
                                                    store.update_settings(|s| {
                                                        s.parental
                                                            .allowed_video_ids
                                                            .retain(|v| v != &id_rem);
                                                    });
                                                },
                                            ));
                                        }
                                        row
                                    })),
                            ))
                    },
                )),
        )
}

fn render_proxy_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    view()
        .gap_4()
        .child(ui_section_header(
            "Native Rust Proxy / Tor",
            Some(SharedString::from(
                "Route extraction, RSS, libmpv streams, and optional enrichment traffic through SOCKS5h (remote DNS) or HTTP(S).",
            )),
        ))
        .child(
            ui_surface()
                .gap_3()
                .child(ui_switch(
                    move || store.settings.with(|s| s.proxy.enabled),
                    "Enable outbound proxy routing across extraction, streams, and enrichment",
                    move |on| store.update_settings(|s| s.proxy.enabled = on),
                ))
                .child(setting_row(
                    "Protocol",
                    "SOCKS5h resolves DNS remotely (recommended for Tor).",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(proxy_proto_pill(
                            store,
                            "SOCKS5h (Tor)",
                            ProxyProtocol::Socks5h,
                        ))
                        .child(proxy_proto_pill(store, "HTTP", ProxyProtocol::Http))
                        .child(proxy_proto_pill(store, "HTTPS", ProxyProtocol::Https))
                        .child(ui_button(
                            "Apply Tor Preset (127.0.0.1:9050)",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                drafts.proxy_host.set("127.0.0.1".to_owned());
                                drafts.proxy_port.set("9050".to_owned());
                                store.update_settings(|s| {
                                    s.proxy.enabled = true;
                                    s.proxy.protocol = ProxyProtocol::Socks5h;
                                    s.proxy.host = "127.0.0.1".to_owned();
                                    s.proxy.port = 9050;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Host & Port",
                    "Editable proxy hostname or IP address and TCP port (1-65535).",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(drafts.proxy_host, "127.0.0.1".to_owned(), move |_| {
                                save_proxy_endpoint(store, drafts);
                            })
                            .w(px(180.0)),
                        )
                        .child(
                            ui_input(drafts.proxy_port, "9050".to_owned(), move |_| {
                                save_proxy_endpoint(store, drafts);
                            })
                            .w(px(80.0)),
                        )
                        .child(ui_button(
                            "Save Endpoint",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || save_proxy_endpoint(store, drafts),
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Proxy Authentication (Optional)",
                    "Username and in-memory password (passwords are never exported to backups).",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(drafts.proxy_username, "Username".to_owned(), move |_| {
                                save_proxy_credentials(store, drafts);
                            })
                            .w(px(140.0)),
                        )
                        .child(
                            ui_input(drafts.proxy_password, "Password".to_owned(), move |_| {
                                save_proxy_credentials(store, drafts);
                            })
                            .masked(true)
                            .w(px(140.0)),
                        )
                        .child(ui_button(
                            "Save Auth",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || save_proxy_credentials(store, drafts),
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Bypass Hosts",
                    "Comma-separated hostnames bypassing the outbound proxy.",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                drafts.proxy_bypass,
                                "localhost, 127.0.0.1".to_owned(),
                                move |_| save_proxy_bypass(store, drafts),
                            )
                            .w(px(260.0)),
                        )
                        .child(ui_button(
                            "Save Bypass",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || save_proxy_bypass(store, drafts),
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Connectivity Test",
                    "Verifies live HTTPS reachability and measures round-trip latency.",
                    view()
                        .gap_2()
                        .child(ui_button(
                            move || {
                                SharedString::from(if store.proxy_testing.get() {
                                    "Testing Proxy..."
                                } else {
                                    "Test Proxy"
                                })
                            },
                            ButtonVariant::Primary,
                            ControlSize::Sm,
                            move || store.test_proxy_connection(),
                        ))
                        .child(dynamic(move || {
                            store.proxy_test_status.get().map(|msg| {
                                text(msg)
                                    .selectable(true)
                                    .text_xs()
                                    .text_color(move || theme().primary)
                            })
                        })),
                )),
        )
}

fn save_proxy_endpoint(store: AppStore, drafts: SettingsDrafts) {
    let host = drafts.proxy_host.get_untracked().trim().to_owned();
    let port = drafts
        .proxy_port
        .get_untracked()
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0);
    store.update_settings(|s| {
        if !host.is_empty() {
            s.proxy.host = host;
        }
        if let Some(p) = port {
            s.proxy.port = p;
        }
    });
}

fn save_proxy_credentials(store: AppStore, drafts: SettingsDrafts) {
    let user = drafts.proxy_username.get_untracked().trim().to_owned();
    let pass = drafts.proxy_password.get_untracked();
    store.update_settings(|s| {
        s.proxy.username = (!user.is_empty()).then_some(user);
        s.proxy.password = (!pass.is_empty()).then_some(pass);
    });
}

fn save_proxy_bypass(store: AppStore, drafts: SettingsDrafts) {
    let hosts: Vec<String> = drafts
        .proxy_bypass
        .get_untracked()
        .split(',')
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .collect();
    store.update_settings(|s| s.proxy.bypass_hosts = hosts);
}

fn render_extraction_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    view()
        .gap_4()
        .child(ui_section_header(
            "Extraction Router & Invidious / Piped Instance Manager",
            Some(SharedString::from(
                "Pure-Rust rustypipe + conditional ETag RSS + self-hosted Invidious or Piped failover with latency probing.",
            )),
        ))
        .child(
            ui_surface()
                .gap_3()
                .child(setting_row(
                    "Backend Preference",
                    "Choose local-first extraction, self-hosted privacy proxy instance first, or RSS-only subscriptions.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(backend_pref_pill(
                            store,
                            "Local First",
                            BackendPreference::LocalFirst,
                        ))
                        .child(backend_pref_pill(
                            store,
                            "Proxy First",
                            BackendPreference::ProxyFirst,
                        ))
                        .child(backend_pref_pill(
                            store,
                            "RSS Only",
                            BackendPreference::RssOnly,
                        )),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.general.backend_fallback),
                    "Automatically fall back across configured backends on error",
                    move |on| store.update_settings(|s| s.general.backend_fallback = on),
                ))
                .child(ui_switch(
                    move || store.settings.with(|s| s.use_rss_feeds),
                    "Prefer conditional ETag Atom/RSS polling for subscription refreshes",
                    move |on| store.update_settings(|s| s.use_rss_feeds = on),
                )),
        )
        // Self-hosted Invidious / Piped Instance Manager Card
        .child(
            ui_surface()
                .gap_3()
                .child(
                    text("Invidious / Piped Instance Manager")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(setting_row(
                    "Instance Protocol",
                    "Select REST API protocol for your configured self-hosted privacy instance.",
                    view()
                        .flex_row()
                        .gap_1()
                        .child(ui_pill_toggle(
                            "Invidious",
                            move || {
                                if store.settings.with(|s| {
                                    s.proxy_instance_protocol == ProxyInstanceProtocol::Invidious
                                }) {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || {
                                let url = store
                                    .settings
                                    .with_untracked(|s| s.custom_proxy_instance_url.clone())
                                    .unwrap_or_default();
                                drafts.instance_url.set(url);
                                store.update_settings(|s| {
                                    s.proxy_instance_protocol = ProxyInstanceProtocol::Invidious;
                                });
                            },
                        ))
                        .child(ui_pill_toggle(
                            "Piped",
                            move || {
                                if store.settings.with(|s| {
                                    s.proxy_instance_protocol == ProxyInstanceProtocol::Piped
                                }) {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || {
                                let url = store
                                    .settings
                                    .with_untracked(|s| s.piped_instance_url.clone())
                                    .unwrap_or_default();
                                drafts.instance_url.set(url);
                                store.update_settings(|s| {
                                    s.proxy_instance_protocol = ProxyInstanceProtocol::Piped;
                                });
                            },
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Primary Custom Instance URL",
                    "Base HTTPS URL of your Invidious or Piped server.",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                drafts.instance_url,
                                "https://invidious.example.org".to_owned(),
                                move |_| save_primary_instance_url(store, drafts),
                            )
                            .w(px(260.0)),
                        )
                        .child(ui_button(
                            "Save URL",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || save_primary_instance_url(store, drafts),
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Fallback Instance List",
                    "Additional backup instance URLs probed and ranked by latency for failover.",
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.fallback_instance,
                                        "https://backup-instance.example".to_owned(),
                                        move |_| add_fallback_instance(store, drafts),
                                    )
                                    .w(px(240.0)),
                                )
                                .child(ui_button(
                                    "Add Fallback",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || add_fallback_instance(store, drafts),
                                )),
                        )
                        .child(dynamic(move || {
                            let list = store
                                .settings
                                .with(|s| s.proxy_fallback_instances.clone());
                            let mut row = view().flex_row().flex_wrap().gap_1();
                            for url in list {
                                let u_rem = url.clone();
                                row = row.child(ui_button(
                                    SharedString::from(format!("{url} x")),
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || {
                                        store.update_settings(|s| {
                                            s.proxy_fallback_instances.retain(|u| u != &u_rem);
                                        });
                                    },
                                ));
                            }
                            row
                        })),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Health & Latency Probe",
                    "Benchmarks all configured instances and ranks fastest healthy servers first.",
                    ui_button(
                        "Probe Instance Latency",
                        ButtonVariant::Primary,
                        ControlSize::Sm,
                        move || store.probe_proxy_instances(),
                    ),
                ))
                .child(dynamic(move || {
                    let health = store.proxy_instance_health.get();
                    if health.is_empty() {
                        return None;
                    }
                    let mut col = view().gap_1();
                    for h in health {
                        let badge = if h.healthy {
                            let ms = h
                                .latency_ms
                                .map(|m| format!("{m} ms"))
                                .unwrap_or_else(|| "OK".to_owned());
                            ui_badge(format!("Healthy ({ms})"), BadgeTone::Success)
                        } else {
                            ui_badge("Unreachable".to_owned(), BadgeTone::Danger)
                        };
                        col = col.child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(move || theme().background)
                                .border_1()
                                .border_color(move || theme().border)
                                .child(
                                    text(h.base_url)
                                        .text_xs()
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(h.detail.map(|d| {
                                            text(d)
                                                .text_xs()
                                                .text_color(move || theme().muted_foreground)
                                        }))
                                        .child(badge),
                                ),
                        );
                    }
                    Some(col)
                })),
        )
}

fn save_primary_instance_url(store: AppStore, drafts: SettingsDrafts) {
    let trimmed = drafts.instance_url.get_untracked().trim().to_owned();
    let opt = (!trimmed.is_empty()).then_some(trimmed);
    store.update_settings(|s| match s.proxy_instance_protocol {
        ProxyInstanceProtocol::Invidious => s.custom_proxy_instance_url = opt,
        ProxyInstanceProtocol::Piped => s.piped_instance_url = opt,
    });
}

fn add_fallback_instance(store: AppStore, drafts: SettingsDrafts) {
    let trimmed = drafts.fallback_instance.get_untracked().trim().to_owned();
    if trimmed.is_empty() {
        return;
    }
    store.update_settings(|s| {
        if !s.proxy_fallback_instances.contains(&trimmed) {
            s.proxy_fallback_instances.push(trimmed);
        }
    });
    drafts.fallback_instance.set(String::new());
}

fn render_packs_section(store: AppStore) -> impl IntoElement {
    view()
        .gap_4()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(ui_section_header(
                    "Ed25519-Signed Optional Runtime Packs",
                    Some(SharedString::from(
                        "Keeps the core installer compact while verifying optional runtimes against the compiled-in maintainer Ed25519 key.",
                    )),
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(ui_button(
                            "Install / Update Pack",
                            ButtonVariant::Primary,
                            ControlSize::Sm,
                            move || store.install_pack_from_file(),
                        ))
                        .child(ui_button(
                            "Rescan Packs",
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.refresh_packs(),
                        )),
                ),
        )
        .child(dynamic(move || {
            store.pack_install_status.get().map(|msg| {
                view()
                    .px_3()
                    .py_2()
                    .rounded(move || theme().radius)
                    .bg(move || theme().secondary)
                    .border_1()
                    .border_color(move || theme().border)
                    .child(
                        text(msg)
                            .text_xs()
                            .text_color(move || theme().secondary_foreground),
                    )
            })
        }))
        .child(dynamic(move || {
            let mut col = view().gap_2();
            for pack in store.packs.get() {
                let pack_id = pack.id.clone();
                let is_managed_installed = pack.installed_version.is_some();
                let status = if let Some(ref ver) = pack.installed_version {
                    (format!("Installed v{ver}"), BadgeTone::Success)
                } else if pack.discovered_path.is_some() {
                    ("System PATH Detected".to_owned(), BadgeTone::Primary)
                } else {
                    ("Not Installed".to_owned(), BadgeTone::Neutral)
                };
                col = col.child(
                    ui_surface()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    text(pack.title)
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(ui_badge(status.0, status.1))
                                        .child(if is_managed_installed {
                                            ui_button(
                                                "Uninstall",
                                                ButtonVariant::Danger,
                                                ControlSize::Xs,
                                                move || store.uninstall_pack(&pack_id),
                                            )
                                            .into_element()
                                        } else {
                                            ui_button(
                                                "Install",
                                                ButtonVariant::Outline,
                                                ControlSize::Xs,
                                                move || store.install_pack_from_file(),
                                            )
                                            .into_element()
                                        }),
                                ),
                        )
                        .child(
                            text(pack.description)
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(pack.discovered_path.map(|p| {
                            text(format!("Path: {p}"))
                                .selectable(true)
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                        })),
                );
            }
            col
        }))
        // Optional Offline Whisper Speech-to-Text Pack & GGML Model Tier Selector
        .child(render_whisper_pack_card(store))
}

fn render_data_about_section(store: AppStore, drafts: SettingsDrafts) -> impl IntoElement {
    let sub_formats: [(&str, ExchangeFormat); 6] = [
        ("OPML 2.0", ExchangeFormat::Opml),
        ("NDJSON Database", ExchangeFormat::NdjsonDb),
        ("Takeout CSV", ExchangeFormat::TakeoutCsv),
        ("Takeout JSON", ExchangeFormat::TakeoutJson),
        (
            "Mobile Subscriptions JSON",
            ExchangeFormat::MobileSubscriptionsJson,
        ),
        ("Portable JSON", ExchangeFormat::PortableJson),
    ];

    view()
        .gap_4()
        .child(ui_section_header(
            "Data Backup, Encrypted Sync, Shortcuts & About",
            Some(SharedString::from(
                "Multi-format library import/export, Full Single-File ZIP Backup, ECSP v1 encrypted CRDT sync, remappable keyboard shortcuts, opt-in update checks, and diagnostics.",
            )),
        ))
        // Card 1: Multi-Format Import / Export & Full Single-File ZIP Backup
        .child(
            ui_surface()
                .gap_3()
                .child(
                    text("Import / Export & Full Single-File ZIP Backup")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(setting_row(
                    "YouTube & FreeShow Importers",
                    "Import full Google Takeout YouTube .zip archives (or individual subscriptions.csv, playlist .csv, watch-history.json/.html, search-history.json, .opml), FreeShow .project/.show exports, or NDJSON .db backups in one click.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_2()
                        .child(ui_button(
                            "Import YouTube Export",
                            ButtonVariant::Primary,
                            ControlSize::Sm,
                            move || store.import_youtube_export_from_file(),
                        ))
                        .child(ui_button(
                            "Import FreeShow Export",
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.import_freeshow_export_from_file(),
                        ))
                        .child(ui_button(
                            "Import NDJSON (.db)",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || store.import_ndjson_backup_from_file(),
                        )),
                ))
                .child(ui_separator())
                .child(setting_row(
                    "Full Single-File ZIP Backup & Restore",
                    "Archives profiles, nested folders, subscriptions, playlists, history, notes, saved searches, and redacted settings (parental/proxy secrets excluded).",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_2()
                        .child(ui_button(
                            "Export Full ZIP Backup",
                            ButtonVariant::Primary,
                            ControlSize::Sm,
                            move || store.export_full_zip_backup(),
                        ))
                        .child(ui_button(
                            "Restore Full ZIP Backup",
                            ButtonVariant::Secondary,
                            ControlSize::Sm,
                            move || store.import_full_zip_backup(),
                        ))
                        .child(ui_button(
                            "Copy Profiles JSON",
                            ButtonVariant::Outline,
                            ControlSize::Sm,
                            move || store.export_local_backup_json(),
                        )),
                ))
                .child(ui_separator())
                .child(
                    text("Subscriptions Import / Export")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().muted_foreground),
                )
                .child(view().gap_1().children(sub_formats.into_iter().map(
                    move |(label, fmt)| {
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .py_1()
                            .child(
                                text(label)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().card_foreground),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .gap_1()
                                    .child(ui_button(
                                        "Export",
                                        ButtonVariant::Secondary,
                                        ControlSize::Xs,
                                        move || {
                                            store.export_data_to_file(
                                                DataExportKind::Subscriptions,
                                                fmt,
                                            );
                                        },
                                    ))
                                    .child(ui_button(
                                        "Import",
                                        ButtonVariant::Outline,
                                        ControlSize::Xs,
                                        move || {
                                            store.import_data_from_file(
                                                DataExportKind::Subscriptions,
                                                fmt,
                                            );
                                        },
                                    )),
                            )
                    },
                )))
                .child(ui_separator())
                .child(setting_row(
                    "Playlists, Watch History & Search History",
                    "Import or export playlists, watch history, and search history as Portable JSON or NDJSON Database.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(ui_button(
                            "Export Playlists JSON",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                store.export_data_to_file(
                                    DataExportKind::Playlists,
                                    ExchangeFormat::PortableJson,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Import Playlists JSON",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || {
                                store.import_data_from_file(
                                    DataExportKind::Playlists,
                                    ExchangeFormat::PortableJson,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Import Playlists CSV",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || {
                                store.import_data_from_file(
                                    DataExportKind::Playlists,
                                    ExchangeFormat::TakeoutCsv,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Import Playlists (.db)",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || {
                                store.import_data_from_file(
                                    DataExportKind::Playlists,
                                    ExchangeFormat::NdjsonDb,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Export History JSON",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                store.export_data_to_file(
                                    DataExportKind::History,
                                    ExchangeFormat::PortableJson,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Import History JSON",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || {
                                store.import_data_from_file(
                                    DataExportKind::History,
                                    ExchangeFormat::TakeoutJson,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Import History (.db)",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || {
                                store.import_data_from_file(
                                    DataExportKind::History,
                                    ExchangeFormat::NdjsonDb,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Export Search History JSON",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                store.export_data_to_file(
                                    DataExportKind::SearchHistory,
                                    ExchangeFormat::PortableJson,
                                );
                            },
                        ))
                        .child(ui_button(
                            "Import Search History JSON",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || {
                                store.import_data_from_file(
                                    DataExportKind::SearchHistory,
                                    ExchangeFormat::PortableJson,
                                );
                            },
                        )),
                ))
                .child(dynamic(move || {
                    store.export_status.get().map(|msg| {
                        text(msg)
                            .selectable(true)
                            .text_xs()
                            .text_color(move || theme().primary)
                    })
                })),
        )
        // Card 2: Encrypted Zero-Knowledge Multi-Device Sync (ECSP v1)
        .child(
            ui_surface()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Encrypted Multi-Device Sync (ECSP v1 CRDT)")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(dynamic(move || {
                            let status = store.sync_status.get();
                            let label = match status.last_synced_unix {
                                Some(ts) => format!("Last sync: {ts}"),
                                None => "Never synced".to_owned(),
                            };
                            ui_badge(label, BadgeTone::Neutral)
                        })),
                )
                .child(setting_row(
                    "Sync Transport",
                    "Strictly disabled by default; envelopes are Argon2id + HMAC-SHA256-CTR encrypted before leaving your device.",
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .child(sync_pill(store, "Disabled", SyncTransportKind::Disabled))
                        .child(sync_pill(
                            store,
                            "Local Folder",
                            SyncTransportKind::LocalFolder,
                        ))
                        .child(sync_pill(store, "WebDAV", SyncTransportKind::WebDav))
                        .child(sync_pill(store, "LAN Peer", SyncTransportKind::LanPeer)),
                ))
                .child(setting_row(
                    "Device Label",
                    "Identifies this workstation in CRDT merge timestamps.",
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            ui_input(
                                drafts.sync_device,
                                "Desktop Workstation".to_owned(),
                                move |val| {
                                    let name = val.trim().to_owned();
                                    if !name.is_empty() {
                                        store.update_sync_settings(|s| s.device_name = name);
                                    }
                                },
                            )
                            .w(px(220.0)),
                        )
                        .child(ui_button(
                            "Save",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                let name = drafts.sync_device.get_untracked().trim().to_owned();
                                if !name.is_empty() {
                                    store.update_sync_settings(|s| s.device_name = name);
                                }
                            },
                        )),
                ))
                // Transport-specific inputs (rendered via `when` so inputs keep focus)
                .child(when(
                    move || {
                        store
                            .sync_config
                            .with(|c| c.transport == SyncTransportKind::LocalFolder)
                    },
                    move || {
                        setting_row(
                            "Local Sync Folder Path",
                            "Local or cloud-mounted directory where encrypted ECSP envelopes are exchanged.",
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.sync_folder,
                                        "C:\\Users\\you\\Sync\\EcclesiaTube".to_owned(),
                                        move |val| {
                                            let p = val.trim().to_owned();
                                            store.update_sync_settings(|s| {
                                                s.folder_path = (!p.is_empty()).then_some(p);
                                            });
                                        },
                                    )
                                    .w(px(260.0)),
                                )
                                .child(ui_button(
                                    "Save Path",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let p =
                                            drafts.sync_folder.get_untracked().trim().to_owned();
                                        store.update_sync_settings(|s| {
                                            s.folder_path = (!p.is_empty()).then_some(p);
                                        });
                                    },
                                )),
                        )
                    },
                ))
                .child(when(
                    move || {
                        store
                            .sync_config
                            .with(|c| c.transport == SyncTransportKind::WebDav)
                    },
                    move || {
                        setting_row(
                            "WebDAV Endpoint & Credentials",
                            "HTTPS WebDAV directory URL, username, and session password.",
                            view()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.sync_webdav_url,
                                        "https://dav.example.org/ecclesiatube/".to_owned(),
                                        move |_| save_sync_webdav(store, drafts),
                                    )
                                    .w(px(300.0)),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            ui_input(
                                                drafts.sync_webdav_user,
                                                "WebDAV username".to_owned(),
                                                move |_| save_sync_webdav(store, drafts),
                                            )
                                            .w(px(140.0)),
                                        )
                                        .child(
                                            ui_input(
                                                store.sync_webdav_password_draft,
                                                "WebDAV password".to_owned(),
                                                |_| {},
                                            )
                                            .masked(true)
                                            .w(px(140.0)),
                                        )
                                        .child(ui_button(
                                            "Save WebDAV",
                                            ButtonVariant::Secondary,
                                            ControlSize::Xs,
                                            move || save_sync_webdav(store, drafts),
                                        )),
                                ),
                        )
                    },
                ))
                .child(when(
                    move || {
                        store
                            .sync_config
                            .with(|c| c.transport == SyncTransportKind::LanPeer)
                    },
                    move || {
                        setting_row(
                            "LAN Peer Address",
                            "Socket address (host:port) of a peer running Ecclesia Tube LAN sync.",
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        drafts.sync_lan_peer,
                                        "192.168.1.50:48720".to_owned(),
                                        move |val| {
                                            let p = val.trim().to_owned();
                                            store.update_sync_settings(|s| {
                                                s.lan_peer = (!p.is_empty()).then_some(p);
                                            });
                                        },
                                    )
                                    .w(px(220.0)),
                                )
                                .child(ui_button(
                                    "Save Peer",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        let p =
                                            drafts.sync_lan_peer.get_untracked().trim().to_owned();
                                        store.update_sync_settings(|s| {
                                            s.lan_peer = (!p.is_empty()).then_some(p);
                                        });
                                    },
                                )),
                        )
                    },
                ))
                .child(when(
                    move || {
                        store
                            .sync_config
                            .with(|c| c.transport != SyncTransportKind::Disabled)
                    },
                    move || {
                        setting_row(
                            "ECSP v1 Encryption Passphrase & Sync Now",
                            "Held strictly in memory during push/pull; never written to disk.",
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui_input(
                                        store.sync_passphrase_draft,
                                        "Sync passphrase (min 6 chars)...".to_owned(),
                                        move |_| store.sync_now(),
                                    )
                                    .masked(true)
                                    .w(px(220.0)),
                                )
                                .child(ui_button(
                                    move || {
                                        SharedString::from(if store.sync_in_progress.get() {
                                            "Syncing..."
                                        } else {
                                            "Sync Now"
                                        })
                                    },
                                    ButtonVariant::Primary,
                                    ControlSize::Sm,
                                    move || store.sync_now(),
                                )),
                        )
                    },
                ))
                .child(dynamic(move || {
                    store.sync_message.get().map(|msg| {
                        text(msg)
                            .selectable(true)
                            .text_xs()
                            .text_color(move || theme().primary)
                    })
                })),
        )
        // Card 3: Remappable Keyboard Shortcuts Editor (ShortcutRegistry)
        .child(
            ui_surface()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Remappable Keyboard Shortcuts")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(ui_pill_toggle(
                                    "Default Desktop",
                                    move || {
                                        if store.settings.with(|s| {
                                            s.shortcuts.preset == ShortcutPreset::DefaultDesktop
                                        }) {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || {
                                        store.set_shortcut_preset(ShortcutPreset::DefaultDesktop);
                                    },
                                ))
                                .child(ui_pill_toggle(
                                    "Vim Keymap",
                                    move || {
                                        if store.settings.with(|s| {
                                            s.shortcuts.preset == ShortcutPreset::VimNavigation
                                        }) {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || {
                                        store.set_shortcut_preset(ShortcutPreset::VimNavigation);
                                    },
                                ))
                                .child(ui_button(
                                    "Cheat-Sheet (Shift+?)",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || store.shortcuts_modal_open.set(true),
                                ))
                                .child(ui_button(
                                    "Reset Defaults",
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || store.reset_all_shortcuts(),
                                )),
                        ),
                )
                // Conflict warning badge
                .child(dynamic(move || {
                    let conflicts = store.shortcut_conflicts.get();
                    (!conflicts.is_empty()).then(|| {
                        view()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(move || theme().destructive)
                            .bg(move || theme().background)
                            .child(
                                text(format!(
                                    "Warning: {} conflicting key binding(s) detected in overlapping scopes.",
                                    conflicts.len()
                                ))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().destructive),
                            )
                    })
                }))
                // Scope tabs + filter input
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
                                .gap_1()
                                .child(shortcut_scope_pill(
                                    drafts,
                                    "Player",
                                    ShortcutScope::Player,
                                ))
                                .child(shortcut_scope_pill(
                                    drafts,
                                    "Global",
                                    ShortcutScope::Global,
                                ))
                                .child(shortcut_scope_pill(
                                    drafts,
                                    "Browse / Vim",
                                    ShortcutScope::BrowseList,
                                )),
                        )
                        .child(
                            ui_input(
                                drafts.shortcut_filter,
                                "Filter shortcut actions...".to_owned(),
                                |_| {},
                            )
                            .w(px(220.0)),
                        ),
                )
                // Inline chord rebind bar (outside dynamic so typing never loses focus)
                .child(when(
                    move || drafts.editing_shortcut.with(Option::is_some),
                    move || {
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .bg(move || theme().secondary)
                            .border_1()
                            .border_color(move || theme().border)
                            .child(
                                text(move || {
                                    let label = drafts
                                        .editing_shortcut
                                        .get()
                                        .map(shortcut_action_label)
                                        .unwrap_or("Action");
                                    SharedString::from(format!("Rebind {label}:"))
                                })
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().secondary_foreground),
                            )
                            .child(
                                ui_input(
                                    drafts.shortcut_chord,
                                    "e.g. Ctrl+Shift+P, Space, K...".to_owned(),
                                    move |_| {
                                        if let Some(act) = drafts.editing_shortcut.get_untracked() {
                                            let chord = drafts.shortcut_chord.get_untracked();
                                            store.rebind_shortcut(act, &chord);
                                            drafts.editing_shortcut.set(None);
                                        }
                                    },
                                )
                                .w(px(200.0)),
                            )
                            .child(ui_button(
                                "Apply Chord",
                                ButtonVariant::Primary,
                                ControlSize::Xs,
                                move || {
                                    if let Some(act) = drafts.editing_shortcut.get_untracked() {
                                        let chord = drafts.shortcut_chord.get_untracked();
                                        store.rebind_shortcut(act, &chord);
                                        drafts.editing_shortcut.set(None);
                                    }
                                },
                            ))
                            .child(ui_button(
                                "Cancel",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || drafts.editing_shortcut.set(None),
                            ))
                    },
                ))
                // Interactive Shortcut Binding Rows
                .child(dynamic(move || {
                    let scope = drafts.shortcut_scope.get();
                    let filter = drafts.shortcut_filter.get().trim().to_ascii_lowercase();
                    let bindings = store.shortcut_bindings();

                    let mut list = view().gap_1();
                    for (action, chord_opt) in bindings {
                        if action.scope() != scope {
                            continue;
                        }
                        let label = shortcut_action_label(action);
                        let chord_text = chord_opt
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "Unbound".to_owned());
                        if !filter.is_empty()
                            && !label.to_ascii_lowercase().contains(&filter)
                            && !chord_text.to_ascii_lowercase().contains(&filter)
                        {
                            continue;
                        }
                        let chord_for_edit = chord_text.clone();
                        list = list.child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .bg(move || theme().background)
                                .child(
                                    text(label)
                                        .text_xs()
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .child(ui_keycap(chord_text))
                                        .child(ui_button(
                                            "Rebind",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || {
                                                drafts.shortcut_chord.set(chord_for_edit.clone());
                                                drafts.editing_shortcut.set(Some(action));
                                            },
                                        ))
                                        .child(ui_button(
                                            "Unbind",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.unbind_shortcut(action),
                                        ))
                                        .child(ui_button(
                                            "Reset",
                                            ButtonVariant::Ghost,
                                            ControlSize::Xs,
                                            move || store.reset_shortcut(action),
                                        )),
                                ),
                        );
                    }
                    list
                })),
        )
        // Card 4: Opt-In Update Checker & About / Diagnostics / Licenses
        .child(
            ui_surface()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text(format!("Ecclesia Tube v{}", env!("CARGO_PKG_VERSION")))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(ui_badge("Zero Telemetry", BadgeTone::Success)),
                )
                .child(setting_row(
                    "Opt-In Release Update Checker",
                    "Strictly disabled by default; checks GitHub Releases over your configured proxy/Tor only when triggered or opted in.",
                    view()
                        .gap_2()
                        .child(ui_switch(
                            move || store.settings.with(|s| s.general.check_for_updates),
                            "Check for updates on startup (opt-in)",
                            move |on| {
                                store.update_settings(|s| s.general.check_for_updates = on);
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(ui_button(
                                    move || {
                                        SharedString::from(if store.update_checking.get() {
                                            "Checking Releases..."
                                        } else {
                                            "Check for Updates"
                                        })
                                    },
                                    ButtonVariant::Secondary,
                                    ControlSize::Sm,
                                    move || store.check_for_updates(),
                                ))
                                .child(dynamic(move || {
                                    store.latest_release_url.get().map(|url| {
                                        ui_button(
                                            "Open Release Page",
                                            ButtonVariant::Primary,
                                            ControlSize::Sm,
                                            move || store.open_external_url(&url),
                                        )
                                    })
                                })),
                        )
                        .child(dynamic(move || {
                            store.update_status.get().map(|msg| {
                                text(msg)
                                    .selectable(true)
                                    .text_xs()
                                    .text_color(move || theme().primary)
                            })
                        })),
                ))
                .child(ui_separator())
                .child(
                    view()
                        .gap_1()
                        .child(
                            text("Runtime Diagnostics")
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text(move || {
                                let mpv = if store.libmpv_available.get() {
                                    "Loaded (Direct2D)"
                                } else {
                                    "Not Loaded"
                                };
                                let subs_n = store.subscriptions.with(Vec::len);
                                let pls_n = store.playlists.with(Vec::len);
                                let hist_n = store.history.with(Vec::len);
                                SharedString::from(format!(
                                    "EccleSoft Labs | Pure Rust + Native Shell (NSH) 0.11 | libmpv: {mpv} | SQLite WAL + FTS5 | {subs_n} subscriptions, {pls_n} playlists, {hist_n} history entries"
                                ))
                            })
                            .selectable(true)
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(
                            text("Open-Source Licenses: Ecclesia Tube core (MIT/Apache-2.0); utilizes Native Shell (NSH), SQLite (Public Domain), libmpv (LGPL-2.1+/GPL-2.0+), rustypipe (GPL-3.0), Argon2id, ureq, and quick-xml.")
                                .selectable(true)
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                ),
        )
}

fn save_sync_webdav(store: AppStore, drafts: SettingsDrafts) {
    let url = drafts.sync_webdav_url.get_untracked().trim().to_owned();
    let user = drafts.sync_webdav_user.get_untracked().trim().to_owned();
    store.update_sync_settings(|s| {
        s.webdav_url = (!url.is_empty()).then_some(url);
        s.webdav_username = (!user.is_empty()).then_some(user);
    });
}

fn shortcut_scope_pill(
    drafts: SettingsDrafts,
    label: &'static str,
    scope: ShortcutScope,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if drafts.shortcut_scope.get() == scope {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || drafts.shortcut_scope.set(scope),
    )
}

fn landing_pill(store: AppStore, label: &'static str, page: LandingPage) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.general.landing_page == page) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.general.landing_page = page),
    )
}

fn progress_mode_pill(
    store: AppStore,
    label: &'static str,
    mode: WatchedProgressMode,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.watched_progress_mode == mode) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.watched_progress_mode = mode),
    )
}

fn theme_mode_pill(store: AppStore, label: &'static str, mode: ThemeMode) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.appearance.theme_mode == mode) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_theme_mode(mode),
    )
}

fn theme_fam_pill(store: AppStore, label: &'static str, family: ThemeFamily) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.appearance.theme_family == family) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_theme_family(family),
    )
}

fn tab_style_pill(store: AppStore, label: &'static str, style: TabBarStyle) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.appearance.tab_bar_style == style) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_tab_bar_style(style),
    )
}

fn cap_geom_pill(store: AppStore, label: &'static str, geom: CaptionGeometry) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.appearance.caption_geometry == geom)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_caption_geometry(geom),
    )
}

fn cap_box_pill(store: AppStore, label: &'static str, style: CaptionBoxStyle) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.appearance.caption_box_style == style)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_caption_box_style(style),
    )
}

fn cap_policy_pill(
    store: AppStore,
    label: &'static str,
    policy: CaptionColorPolicy,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.appearance.caption_color_policy == policy)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_caption_color_policy(policy),
    )
}

fn density_pill(store: AppStore, label: &'static str, density: LayoutDensity) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.appearance.density == density) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_density(density),
    )
}

fn engine_pill(store: AppStore, label: &'static str, engine: PlayerEngineKind) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.player.engine == engine) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_player_engine(engine),
    )
}

fn format_pill(store: AppStore, label: &'static str, mode: StreamFormatMode) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.player.format_mode == mode) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_stream_format_mode(mode),
    )
}

fn quality_pill(store: AppStore, label: &'static str, quality: MediaQuality) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.player.default_quality == quality) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_quality(quality),
    )
}

fn view_mode_pill(store: AppStore, label: &'static str, mode: ViewingMode) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.default_viewing_mode == mode)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.update_settings(|s| s.player.default_viewing_mode = mode);
            store.viewing_mode.set(mode);
        },
    )
}

fn ext_pill(
    store: AppStore,
    label: &'static str,
    preset: ExternalPlayerPreset,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.player.external_player == preset) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.player.external_player = preset),
    )
}

fn sb_action_pill(
    store: AppStore,
    cat: SponsorCategory,
    label: &'static str,
    action: SponsorAction,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            let cur = store.settings.with(|s| {
                s.enrichment
                    .sponsor_rules
                    .iter()
                    .find(|r| r.category == cat)
                    .map(|r| r.action)
            });
            if cur == Some(action) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_sponsor_category_action(cat, action),
    )
}

fn proxy_proto_pill(
    store: AppStore,
    label: &'static str,
    proto: ProxyProtocol,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.settings.with(|s| s.proxy.protocol == proto) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.proxy.protocol = proto),
    )
}

fn backend_pref_pill(
    store: AppStore,
    label: &'static str,
    pref: BackendPreference,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.general.backend_preference == pref)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.general.backend_preference = pref),
    )
}

fn sync_pill(
    store: AppStore,
    label: &'static str,
    transport: SyncTransportKind,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store.sync_config.with(|c| c.transport == transport) {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.set_sync_transport(transport),
    )
}

fn autoplay_pill(store: AppStore, label: &'static str, policy: AutoplayPolicy) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.autoplay_policy == policy)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.player.enhancements.autoplay_policy = policy),
    )
}

fn codec_pill(
    store: AppStore,
    label: &'static str,
    codec: VideoCodecPreference,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.preferred_codec == codec)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.player.enhancements.preferred_codec = codec),
    )
}

fn fullscreen_quality_pill(
    store: AppStore,
    label: &'static str,
    quality: MediaQuality,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.default_fullscreen_quality == quality)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.update_settings(|s| s.player.enhancements.default_fullscreen_quality = quality);
        },
    )
}

fn playlist_quality_pill(
    store: AppStore,
    label: &'static str,
    quality: MediaQuality,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.default_playlist_quality == quality)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.update_settings(|s| s.player.enhancements.default_playlist_quality = quality);
        },
    )
}

fn shorts_pill(store: AppStore, label: &'static str, behavior: ShortsBehavior) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.shorts_behavior == behavior)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.player.enhancements.shorts_behavior = behavior),
    )
}

fn wheel_primary_pill(
    store: AppStore,
    label: &'static str,
    action: WheelAction,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.wheel.primary_action == action)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.player.enhancements.wheel.primary_action = action),
    )
}

fn wheel_shift_pill(store: AppStore, label: &'static str, action: WheelAction) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.wheel.shift_action == action)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.player.enhancements.wheel.shift_action = action),
    )
}

fn filter_preset_pill(
    store: AppStore,
    label: &'static str,
    preset: VideoFilterPreset,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.filters.preset == preset)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.update_settings(|s| {
                s.player.enhancements.filters = preset.to_settings();
            });
        },
    )
}

fn mini_corner_pill(
    store: AppStore,
    label: &'static str,
    corner: MiniPlayerCorner,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.scroll_mini_player.corner == corner)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.update_settings(|s| s.player.enhancements.scroll_mini_player.corner = corner);
        },
    )
}

fn mini_size_pill(store: AppStore, label: &'static str, size: MiniPlayerSize) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.scroll_mini_player.size == size)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.update_settings(|s| s.player.enhancements.scroll_mini_player.size = size);
        },
    )
}

fn screenshot_fmt_pill(
    store: AppStore,
    label: &'static str,
    format: ScreenshotFormat,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.enhancements.screenshot_format == format)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || {
            store.update_settings(|s| {
                s.player.enhancements.screenshot_format = format;
                s.player.screenshot_format = format;
            });
        },
    )
}

fn screenshot_dest_pill(
    store: AppStore,
    label: &'static str,
    dest: ScreenshotDestination,
) -> impl IntoElement {
    ui_pill_toggle(
        label,
        move || {
            if store
                .settings
                .with(|s| s.player.screenshot_destination == dest)
            {
                PillState::Selected
            } else {
                PillState::Inactive
            }
        },
        move || store.update_settings(|s| s.player.screenshot_destination = dest),
    )
}

fn render_typography_card(store: AppStore) -> impl IntoElement {
    let font_search: Signal<String> = signal(String::new());
    let font_size_draft: Signal<String> = signal(format_font_size_pt(
        store.settings.with_untracked(|s| s.appearance.font_size_pt),
    ));
    let installed_fonts: Signal<Vec<String>> = signal(if store.is_in_memory {
        vec![
            "Arial".to_owned(),
            "Calibri".to_owned(),
            "Georgia".to_owned(),
            "Inter".to_owned(),
            "Segoe UI".to_owned(),
            "Times New Roman".to_owned(),
            "Verdana".to_owned(),
        ]
    } else {
        Vec::new()
    });
    let fonts_loading: Signal<bool> = signal(!store.is_in_memory);

    if !store.is_in_memory {
        store.spawn_on_root(async move {
            let loaded = blocking(list_installed_system_fonts)
                .await
                .unwrap_or_default();
            installed_fonts.set(loaded);
            fonts_loading.set(false);
        });
    }

    let apply_font_size_input = move |raw: &str| {
        if let Some(parsed) = parse_font_size_pt(raw) {
            store.set_app_font_size_pt(parsed);
            font_size_draft.set(format_font_size_pt(parsed));
        } else {
            let cur = store.settings.with_untracked(|s| s.appearance.font_size_pt);
            font_size_draft.set(format_font_size_pt(cur));
            store.show_transient_toast(
                "Enter a valid font size between 8 and 32 pt (for example 12.34).",
                std::time::Duration::from_secs(3),
            );
        }
    };

    let font_size_presets: [f32; 5] = [12.0, 14.0, 16.0, 18.0, 20.0];

    ui_surface()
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
                            text("App Typography (Font Family & Default Font Size)")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("Pick any installed system font and exact base font size (including decimals such as 12.34 pt) without restarting.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(ui_button(
                            "Refresh Fonts",
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || {
                                if store.is_in_memory {
                                    return;
                                }
                                fonts_loading.set(true);
                                store.spawn_on_root(async move {
                                    let loaded = blocking(list_installed_system_fonts)
                                        .await
                                        .unwrap_or_default();
                                    installed_fonts.set(loaded);
                                    fonts_loading.set(false);
                                });
                            },
                        ))
                        .child(ui_button(
                            "Reset Typography",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || {
                                store.reset_app_typography();
                                font_size_draft.set(format_font_size_pt(DEFAULT_APP_FONT_SIZE_PT));
                            },
                        )),
                ),
        )
        // Default App Font Size controls (supports exact decimal entry such as 12.34 pt)
        .child(setting_row(
            "Default App Font Size (8-32 pt)",
            "Type any exact number (e.g. 12.34) or use the slider and quick presets (default 14 pt).",
            view()
                .w(px(340.0))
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
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(
                                    ui_input(
                                        font_size_draft,
                                        "e.g. 12.34".to_owned(),
                                        move |raw| apply_font_size_input(raw),
                                    )
                                    .w(px(92.0)),
                                )
                                .child(
                                    text("pt")
                                        .text_xs()
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(ui_button(
                                    "Apply",
                                    ButtonVariant::Primary,
                                    ControlSize::Xs,
                                    move || {
                                        let raw = font_size_draft.get_untracked();
                                        apply_font_size_input(&raw);
                                    },
                                )),
                        )
                        .child(
                            view()
                                .flex_row()
                                .gap_1()
                                .child(ui_button(
                                    "-",
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || {
                                        store.adjust_app_font_size_pt(-0.5);
                                        let cur = store
                                            .settings
                                            .with_untracked(|s| s.appearance.font_size_pt);
                                        font_size_draft.set(format_font_size_pt(cur));
                                    },
                                ))
                                .child(ui_button(
                                    "14 pt",
                                    ButtonVariant::Ghost,
                                    ControlSize::Xs,
                                    move || {
                                        store.set_app_font_size_pt(DEFAULT_APP_FONT_SIZE_PT);
                                        font_size_draft
                                            .set(format_font_size_pt(DEFAULT_APP_FONT_SIZE_PT));
                                    },
                                ))
                                .child(ui_button(
                                    "+",
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || {
                                        store.adjust_app_font_size_pt(0.5);
                                        let cur = store
                                            .settings
                                            .with_untracked(|s| s.appearance.font_size_pt);
                                        font_size_draft.set(format_font_size_pt(cur));
                                    },
                                )),
                        ),
                )
                .child(ui_slider(
                    move || f64::from(store.settings.with(|s| s.appearance.font_size_pt)),
                    f64::from(MIN_APP_FONT_SIZE_PT),
                    f64::from(MAX_APP_FONT_SIZE_PT),
                    0.25,
                    "Default app font size in points",
                    move |v| {
                        let next = v as f32;
                        store.set_app_font_size_pt(next);
                        let cur = store.settings.with_untracked(|s| s.appearance.font_size_pt);
                        font_size_draft.set(format_font_size_pt(cur));
                    },
                ))
                .child(view().flex_row().flex_wrap().gap_1().children(
                    font_size_presets.into_iter().map(move |pt| {
                        let label = format!("{} pt", format_font_size_pt(pt));
                        ui_pill_toggle(
                            SharedString::from(label),
                            move || {
                                if (store.settings.with(|s| s.appearance.font_size_pt) - pt).abs()
                                    < 0.01
                                {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || {
                                store.set_app_font_size_pt(pt);
                                font_size_draft.set(format_font_size_pt(pt));
                            },
                        )
                    }),
                )),
        ))
        .child(ui_separator())
        // Live Typography Preview Strip
        .child(dynamic(move || {
            let active_font = store.settings.with(|s| s.appearance.font_family.clone());
            let active_pt = format_font_size_pt(store.settings.with(|s| s.appearance.font_size_pt));
            let label = active_font
                .clone()
                .unwrap_or_else(|| "System Default".to_owned());
            let sample = text(
                "Ecclesia Tube: The quick brown fox jumps over the lazy dog 0123456789",
            )
            .text_sm()
            .text_color(move || theme().foreground);
            let sample_el = if let Some(ref fam) = active_font {
                sample.font_family(SharedString::from(fam.clone()))
            } else {
                sample
            };
            view()
                .p_3()
                .gap_1()
                .rounded_lg()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().background)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text(format!("Active Font: {label} ({active_pt} pt)"))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(active_font.is_some().then(|| {
                            ui_button(
                                "Use System Default",
                                ButtonVariant::Ghost,
                                ControlSize::Xs,
                                move || store.set_app_font_family(None),
                            )
                        })),
                )
                .child(sample_el)
        }))
        // Searchable Installed System Fonts Browser
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    ui_input(
                        font_search,
                        "Search installed system fonts (or type a font name and press Enter)..."
                            .to_owned(),
                        move |raw| {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                store.set_app_font_family(None);
                            } else {
                                store.set_app_font_family(Some(trimmed.to_owned()));
                            }
                        },
                    )
                    .flex_1(),
                )
                .child(dynamic(move || {
                    let count = installed_fonts.with(Vec::len);
                    let busy = fonts_loading.get();
                    ui_badge(
                        if busy {
                            "Scanning fonts...".to_owned()
                        } else {
                            format!("{count} installed")
                        },
                        BadgeTone::Neutral,
                    )
                })),
        )
        .child(
            scroll()
                .max_h(px(220.0))
                .rounded_lg()
                .overflow_hidden()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().background)
                .child(dynamic(move || {
                    let query = font_search.get().trim().to_ascii_lowercase();
                    let current = store.settings.with(|s| s.appearance.font_family.clone());
                    let all = installed_fonts.get();
                    let mut list = view().p_2().gap_1();

                    let is_sys_default = current.is_none();
                    if query.is_empty() || "system default".contains(&query) {
                        list = list.child(
                            button()
                                .on_press(move || store.set_app_font_family(None))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .bg(move || {
                                    if is_sys_default {
                                        theme().accent
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .hover(|s| s.bg(move || theme().accent))
                                .child(
                                    text("System Default (OS UI Font)")
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    is_sys_default.then(|| ui_badge("Active", BadgeTone::Primary)),
                                ),
                        );
                    }

                    let mut shown = 0usize;
                    let max_visible = if query.is_empty() { 180 } else { 240 };
                    for fam in &all {
                        if !query.is_empty() && !fam.to_ascii_lowercase().contains(&query) {
                            continue;
                        }
                        if shown >= max_visible {
                            break;
                        }
                        shown += 1;
                        let is_selected = current
                            .as_deref()
                            .is_some_and(|c| c.eq_ignore_ascii_case(fam));
                        let fam_apply = fam.clone();
                        let fam_preview = SharedString::from(fam.clone());
                        list = list.child(
                            button()
                                .on_press(move || {
                                    store.set_app_font_family(Some(fam_apply.clone()));
                                })
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .px_3()
                                .py_1()
                                .rounded_md()
                                .bg(move || {
                                    if is_selected {
                                        theme().accent
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .hover(|s| s.bg(move || theme().accent))
                                .child(
                                    text(fam_preview.clone())
                                        .font_family(fam_preview)
                                        .text_sm()
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    is_selected.then(|| ui_badge("Active", BadgeTone::Primary)),
                                ),
                        );
                    }

                    let total_matching = all
                        .iter()
                        .filter(|f| query.is_empty() || f.to_ascii_lowercase().contains(&query))
                        .count();
                    if total_matching > shown {
                        list = list.child(
                            text(format!(
                                "Showing {shown} of {total_matching} fonts. Type in the search box above to filter all installed fonts."
                            ))
                            .text_xs()
                            .px_3()
                            .py_1()
                            .text_color(move || theme().muted_foreground),
                        );
                    } else if shown == 0 && !query.is_empty() {
                        list = list.child(
                            text("No installed font matched that filter. Press Enter to apply the typed font family name directly.")
                                .text_xs()
                                .px_3()
                                .py_2()
                                .text_color(move || theme().muted_foreground),
                        );
                    }

                    list
                })),
        )
}

fn render_sidebar_channels_settings_card(store: AppStore) -> impl IntoElement {
    let col_choices: [u8; 4] = [2, 3, 4, 5];

    ui_surface()
        .gap_3()
        .child(
            view()
                .gap_1()
                .child(
                    text("Left Sidebar & Subscribed Channels")
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text("Switch sidebar channels between List (24 px avatars) and Grid (larger icons with hover tooltips), choose grid columns per row, or drag the sidebar edge to resize.")
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(setting_row(
            "Sidebar Channels Layout",
            "Also switchable directly from the List/Grid toggle next to Channels in the sidebar.",
            view()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .child(ui_pill_toggle(
                    "List (Avatar + Name)",
                    move || {
                        if store.settings.with(|s| {
                            s.appearance.sidebar_channels_layout == SidebarChannelsLayout::List
                        }) {
                            PillState::Selected
                        } else {
                            PillState::Inactive
                        }
                    },
                    move || store.set_sidebar_channels_layout(SidebarChannelsLayout::List),
                ))
                .child(ui_pill_toggle(
                    "Grid (Larger Icons)",
                    move || {
                        if store.settings.with(|s| {
                            s.appearance.sidebar_channels_layout == SidebarChannelsLayout::Grid
                        }) {
                            PillState::Selected
                        } else {
                            PillState::Inactive
                        }
                    },
                    move || store.set_sidebar_channels_layout(SidebarChannelsLayout::Grid),
                )),
        ))
        .child(ui_separator())
        .child(setting_row(
            "Sidebar Channels Grid Columns (2-5 per row)",
            "Choose how many channel icons appear per row when Channels are in Grid mode.",
            view()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .children(col_choices.into_iter().map(move |cols| {
                    ui_pill_toggle(
                        SharedString::from(format!("{cols} per row")),
                        move || {
                            if store.sidebar_channels_grid_columns() == cols {
                                PillState::Selected
                            } else {
                                PillState::Inactive
                            }
                        },
                        move || store.set_sidebar_channels_grid_columns(cols),
                    )
                })),
        ))
        .child(ui_separator())
        .child(setting_row(
            "Expanded Sidebar Width (148-360 px)",
            "Drag the right edge of the left sidebar (double-click to reset) or adjust directly here.",
            view()
                .w(px(280.0))
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text(move || {
                                SharedString::from(format!(
                                    "{:.0} px",
                                    store.sidebar_width_px.get()
                                ))
                            })
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(move || theme().card_foreground),
                        )
                        .child(ui_button(
                            SharedString::from(format!("Reset {DEFAULT_SIDEBAR_WIDTH_PX} px")),
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || store.reset_sidebar_width(),
                        )),
                )
                .child(ui_slider(
                    move || f64::from(store.sidebar_width_px.get()),
                    f64::from(MIN_SIDEBAR_WIDTH_PX),
                    f64::from(MAX_SIDEBAR_WIDTH_PX),
                    2.0,
                    "Left sidebar width in pixels",
                    move |v| {
                        store.set_sidebar_width_live(v as f32);
                        store.commit_sidebar_width();
                    },
                )),
        ))
}

fn render_ui_style_picker_card(store: AppStore) -> impl IntoElement {
    ui_surface()
        .rounded_xl()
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
                            text(move || store.tr("ui.style.title"))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("Switch live between Cinema Modern and Classic Desktop across Watch, Browse, Channel, Library, and Settings.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(ui_button(
                    "Toggle Style",
                    ButtonVariant::Secondary,
                    ControlSize::Xs,
                    move || store.toggle_ui_layout_style(),
                )),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_3()
                .children(UiLayoutStyle::ALL.into_iter().map(move |style| {
                    let is_active = move || store.ui_layout_style() == style;
                    let (title_key, desc_key) = match style {
                        UiLayoutStyle::CinemaModern => (
                            "ui.style.cinema_modern",
                            "ui.style.cinema_modern_desc",
                        ),
                        UiLayoutStyle::ClassicDesktop => (
                            "ui.style.classic_desktop",
                            "ui.style.classic_desktop_desc",
                        ),
                    };
                    let modern_card = style == UiLayoutStyle::CinemaModern;

                    button()
                        .accessibility_label(SharedString::from(style.display_name()))
                        .selected(is_active)
                        .on_press(move || store.set_ui_layout_style(style))
                        .w(px(300.0))
                        .p_4()
                        .gap_2()
                        .items_start()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || {
                            if is_active() {
                                theme().primary
                            } else {
                                theme().border
                            }
                        })
                        .bg(move || {
                            if is_active() {
                                theme().primary.opacity(0.08)
                            } else {
                                theme().background
                            }
                        })
                        .hover(|s| s.bg(move || theme().accent))
                        .focus_visible(|s| {
                            s.outline(px(2.0)).outline_color(move || theme().ring)
                        })
                        // Compact visual architecture wireframe strip
                        .child(
                            view()
                                .w_full()
                                .h(px(46.0))
                                .p_2()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .rounded_lg()
                                .bg(move || theme().muted)
                                .child(
                                    view()
                                        .w(px(46.0))
                                        .h_full()
                                        .when(modern_card, |v| v.rounded_md())
                                        .when(!modern_card, |v| {
                                            v.rounded_sm()
                                                .border_1()
                                                .border_color(move || theme().border)
                                        })
                                        .bg(move || theme().card),
                                )
                                .child(
                                    view()
                                        .flex_1()
                                        .h_full()
                                        .gap_1()
                                        .justify_center()
                                        .child(
                                            view()
                                                .w_full()
                                                .h(px(14.0))
                                                .when(modern_card, |v| v.rounded_full())
                                                .when(!modern_card, |v| v.rounded_sm())
                                                .bg(move || {
                                                    if is_active() {
                                                        theme().primary.opacity(0.65)
                                                    } else {
                                                        theme().secondary
                                                    }
                                                }),
                                        )
                                        .child(
                                            view()
                                                .w(px(110.0))
                                                .h(px(8.0))
                                                .rounded_full()
                                                .bg(move || theme().card),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    text(move || store.tr(title_key))
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().foreground),
                                )
                                .child(when(is_active, || {
                                    ui_badge("Active", BadgeTone::Primary)
                                })),
                        )
                        .child(
                            text(move || store.tr(desc_key))
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        )
                })),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlToggleId {
    LoopVideo,
    StopPlayback,
    VolumeBooster,
    FocusMode,
    CinemaMode,
    PopoutPip,
    SpeedDecrease,
    SpeedIndicator,
    SpeedIncrease,
    VideoFilters,
    FlipHorizontal,
    FlipVertical,
    Screenshot,
    Shortcuts,
    StatsOverlay,
    Settings,
    TheaterMode,
    RotateVideo,
    AbLoop,
    SponsorBlock,
    ExternalPlayer,
}

impl ControlToggleId {
    const ALL: [Self; 21] = [
        Self::LoopVideo,
        Self::StopPlayback,
        Self::VolumeBooster,
        Self::FocusMode,
        Self::CinemaMode,
        Self::PopoutPip,
        Self::SpeedDecrease,
        Self::SpeedIndicator,
        Self::SpeedIncrease,
        Self::VideoFilters,
        Self::FlipHorizontal,
        Self::FlipVertical,
        Self::Screenshot,
        Self::Shortcuts,
        Self::StatsOverlay,
        Self::Settings,
        Self::TheaterMode,
        Self::RotateVideo,
        Self::AbLoop,
        Self::SponsorBlock,
        Self::ExternalPlayer,
    ];

    const fn icon(self) -> IconId {
        match self {
            Self::LoopVideo => IconId::RepeatOne,
            Self::StopPlayback => IconId::StopSquare,
            Self::VolumeBooster => IconId::VolumeBoost,
            Self::FocusMode => IconId::FocusScreen,
            Self::CinemaMode => IconId::CinemaDim,
            Self::PopoutPip => IconId::PictureInPicture,
            Self::SpeedDecrease => IconId::SpeedDown,
            Self::SpeedIndicator => IconId::Speed,
            Self::SpeedIncrease => IconId::SpeedUp,
            Self::VideoFilters => IconId::VideoFilters,
            Self::FlipHorizontal => IconId::FlipHorizontal,
            Self::FlipVertical => IconId::FlipVertical,
            Self::Screenshot => IconId::Screenshot,
            Self::Shortcuts => IconId::Keyboard,
            Self::StatsOverlay => IconId::CodeBrackets,
            Self::Settings => IconId::Settings,
            Self::TheaterMode => IconId::ExpandPlayer,
            Self::RotateVideo => IconId::RotateCw,
            Self::AbLoop => IconId::Loop,
            Self::SponsorBlock => IconId::Shield,
            Self::ExternalPlayer => IconId::ExternalLink,
        }
    }

    const fn i18n_key(self) -> &'static str {
        match self {
            Self::LoopVideo => "controls.icon.loop_video",
            Self::StopPlayback => "controls.icon.stop_playback",
            Self::VolumeBooster => "controls.icon.volume_booster",
            Self::FocusMode => "controls.icon.focus_mode",
            Self::CinemaMode => "controls.icon.cinema_mode",
            Self::PopoutPip => "controls.icon.popout_pip",
            Self::SpeedDecrease => "controls.icon.speed_decrease",
            Self::SpeedIndicator => "controls.icon.speed_indicator",
            Self::SpeedIncrease => "controls.icon.speed_increase",
            Self::VideoFilters => "controls.icon.video_filters",
            Self::FlipHorizontal => "controls.icon.flip_horizontal",
            Self::FlipVertical => "controls.icon.flip_vertical",
            Self::Screenshot => "controls.icon.screenshot",
            Self::Shortcuts => "controls.icon.shortcuts",
            Self::StatsOverlay => "controls.icon.stats_overlay",
            Self::Settings => "controls.icon.settings",
            Self::TheaterMode => "controls.icon.theater_mode",
            Self::RotateVideo => "controls.icon.rotate_video",
            Self::AbLoop => "controls.icon.ab_loop",
            Self::SponsorBlock => "controls.icon.sponsorblock",
            Self::ExternalPlayer => "controls.icon.external_player",
        }
    }

    const fn is_enabled(self, c: EnhancementBarControls) -> bool {
        match self {
            Self::LoopVideo => c.loop_video,
            Self::StopPlayback => c.stop_playback,
            Self::VolumeBooster => c.volume_booster,
            Self::FocusMode => c.focus_mode,
            Self::CinemaMode => c.cinema_mode,
            Self::PopoutPip => c.popout_pip,
            Self::SpeedDecrease => c.speed_decrease,
            Self::SpeedIndicator => c.speed_indicator,
            Self::SpeedIncrease => c.speed_increase,
            Self::VideoFilters => c.video_filters,
            Self::FlipHorizontal => c.flip_horizontal,
            Self::FlipVertical => c.flip_vertical,
            Self::Screenshot => c.screenshot,
            Self::Shortcuts => c.shortcuts,
            Self::StatsOverlay => c.stats_overlay,
            Self::Settings => c.settings,
            Self::TheaterMode => c.theater_mode,
            Self::RotateVideo => c.rotate_video,
            Self::AbLoop => c.ab_loop,
            Self::SponsorBlock => c.sponsorblock,
            Self::ExternalPlayer => c.external_player,
        }
    }

    fn toggle(self, c: &mut EnhancementBarControls) {
        match self {
            Self::LoopVideo => c.loop_video = !c.loop_video,
            Self::StopPlayback => c.stop_playback = !c.stop_playback,
            Self::VolumeBooster => c.volume_booster = !c.volume_booster,
            Self::FocusMode => c.focus_mode = !c.focus_mode,
            Self::CinemaMode => c.cinema_mode = !c.cinema_mode,
            Self::PopoutPip => c.popout_pip = !c.popout_pip,
            Self::SpeedDecrease => c.speed_decrease = !c.speed_decrease,
            Self::SpeedIndicator => c.speed_indicator = !c.speed_indicator,
            Self::SpeedIncrease => c.speed_increase = !c.speed_increase,
            Self::VideoFilters => c.video_filters = !c.video_filters,
            Self::FlipHorizontal => c.flip_horizontal = !c.flip_horizontal,
            Self::FlipVertical => c.flip_vertical = !c.flip_vertical,
            Self::Screenshot => c.screenshot = !c.screenshot,
            Self::Shortcuts => c.shortcuts = !c.shortcuts,
            Self::StatsOverlay => c.stats_overlay = !c.stats_overlay,
            Self::Settings => c.settings = !c.settings,
            Self::TheaterMode => c.theater_mode = !c.theater_mode,
            Self::RotateVideo => c.rotate_video = !c.rotate_video,
            Self::AbLoop => c.ab_loop = !c.ab_loop,
            Self::SponsorBlock => c.sponsorblock = !c.sponsorblock,
            Self::ExternalPlayer => c.external_player = !c.external_player,
        }
    }
}

fn render_controls_customization_card(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    ui_surface()
        .rounded_xl()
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
                            text(move || store.tr("controls.title"))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("Toggle individual Watch bar icons (hover any tile to inspect its label) and choose bar placement.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(ui_button(
                            "Enable All",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                store.update_settings(|s| {
                                    s.player.enhancements.visible_controls =
                                        EnhancementBarControls::all_enabled();
                                });
                            },
                        ))
                        .child(ui_button(
                            "Reset Bar",
                            ButtonVariant::Ghost,
                            ControlSize::Xs,
                            move || {
                                store.update_settings(|s| {
                                    s.player.enhancements.visible_controls =
                                        EnhancementBarControls::default();
                                    s.player.enhancements.control_bar_placement =
                                        ControlBarPlacement::InsidePlayer;
                                    s.player.enhancements.center_control_bar_expanded = true;
                                    s.player.enhancements.hud_auto_hide = false;
                                });
                            },
                        )),
                ),
        )
        // Checkbox + Monochrome Icon + Hover Tooltip tiles matching the reference Controls matrix
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_2()
                .children(ControlToggleId::ALL.into_iter().map(move |item| {
                    let is_checked = move || {
                        store
                            .settings
                            .with(|s| item.is_enabled(s.player.enhancements.visible_controls))
                    };
                    button()
                        .accessibility_label(move || Some(store.tr(item.i18n_key())))
                        .selected(is_checked)
                        .on_press(move || {
                            store.update_settings(|s| {
                                item.toggle(&mut s.player.enhancements.visible_controls);
                            });
                        })
                        .tooltip(
                            tooltip()
                                .placement(Placement::Top)
                                .offset(Points(6.0))
                                .delay(120.0)
                                .px_2()
                                .py(px(3.0))
                                .rounded_md()
                                .bg(move || {
                                    theme()
                                        .color("hud-scrim")
                                        .unwrap_or_else(|| theme().foreground)
                                        .opacity(0.92)
                                })
                                .shadow_md()
                                .child(
                                    text(move || store.tr(item.i18n_key()))
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            theme()
                                                .color("hud-foreground")
                                                .unwrap_or_else(|| theme().background)
                                        }),
                                ),
                        )
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(move || {
                            if is_checked() {
                                theme().primary.opacity(0.55)
                            } else {
                                theme().border
                            }
                        })
                        .bg(move || {
                            if is_checked() {
                                theme().primary.opacity(0.08)
                            } else {
                                theme().background
                            }
                        })
                        .hover(|s| s.bg(move || theme().accent))
                        .focus_visible(|s| {
                            s.outline(px(2.0)).outline_color(move || theme().ring)
                        })
                        .child(
                            view()
                                .w(px(16.0))
                                .h(px(16.0))
                                .rounded_sm()
                                .border_1()
                                .items_center()
                                .justify_center()
                                .border_color(move || {
                                    if is_checked() {
                                        theme().primary
                                    } else {
                                        theme().border
                                    }
                                })
                                .bg(move || {
                                    if is_checked() {
                                        theme().primary
                                    } else {
                                        AdaptiveColor::TRANSPARENT
                                    }
                                })
                                .child(when(is_checked, move || {
                                    icon_svg(IconId::Check, palette_fn, "primary-foreground", 11.0)
                                })),
                        )
                        .child(ui_icon_monochrome_state(
                            item.icon(),
                            is_checked,
                            palette_fn,
                            "foreground",
                            "muted-foreground",
                            18.0,
                        ))
                })),
        )
        .child(ui_separator())
        // Radio placement options (InsidePlayer vs BelowPlayer)
        .child(
            view()
                .gap_2()
                .children(
                    [
                        (
                            ControlBarPlacement::InsidePlayer,
                            "controls.placement_inside",
                        ),
                        (
                            ControlBarPlacement::BelowPlayer,
                            "controls.placement_below",
                        ),
                    ]
                    .into_iter()
                    .map(move |(placement, label_key)| {
                        let is_selected = move || {
                            store
                                .settings
                                .with(|s| s.player.enhancements.control_bar_placement == placement)
                        };
                        button()
                            .accessibility_label(move || Some(store.tr(label_key)))
                            .selected(is_selected)
                            .on_press(move || {
                                store.update_settings(|s| {
                                    s.player.enhancements.control_bar_placement = placement;
                                });
                            })
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(move || {
                                if is_selected() {
                                    theme().primary
                                } else {
                                    theme().border
                                }
                            })
                            .bg(move || {
                                if is_selected() {
                                    theme().primary.opacity(0.08)
                                } else {
                                    theme().background
                                }
                            })
                            .hover(|s| s.bg(move || theme().accent))
                            .focus_visible(|s| {
                                s.outline(px(2.0)).outline_color(move || theme().ring)
                            })
                            .child(
                                view()
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .border_2()
                                    .items_center()
                                    .justify_center()
                                    .border_color(move || {
                                        if is_selected() {
                                            theme().primary
                                        } else {
                                            theme().muted_foreground
                                        }
                                    })
                                    .child(when(is_selected, || {
                                        view()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded_full()
                                            .bg(move || theme().primary)
                                    })),
                            )
                            .child(
                                text(move || store.tr(label_key))
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().foreground),
                            )
                    }),
                ),
        )
        .child(ui_separator())
        // Center control bar switch
        .child(ui_switch(
            move || {
                store
                    .settings
                    .with(|s| s.player.enhancements.center_control_bar_expanded)
            },
            move || store.tr("controls.center_expanded"),
            move |on| {
                store.update_settings(|s| {
                    s.player.enhancements.center_control_bar_expanded = on;
                });
            },
        ))
        // Windows-taskbar-style HUD Auto-Hide toggle
        .child(ui_switch(
            move || store.settings.with(|s| s.player.enhancements.hud_auto_hide),
            "Auto-hide Watch HUD until hovered (taskbar style)",
            move |on| {
                store.update_settings(|s| {
                    s.player.enhancements.hud_auto_hide = on;
                });
            },
        ))
}

fn render_cinema_mode_block(store: AppStore) -> impl IntoElement {
    let palette_fn = move || store.current_palette();
    view()
        .gap_3()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap_4()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(240.0))
                        .gap_2()
                        .child(
                            text("Lights-Out Cinema Dimming")
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text("Dim the interface outside the video stage, pick a backdrop tint, and preview the effect live.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.cinema.auto_enable_on_play)
                            },
                            "Auto-enable Cinema Dimming on play",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.cinema.auto_enable_on_play = on;
                                });
                            },
                        ))
                        .child(ui_switch(
                            move || {
                                store
                                    .settings
                                    .with(|s| s.player.enhancements.cinema.ambient_glow)
                            },
                            "Ambient glow behind video stage",
                            move |on| {
                                store.update_settings(|s| {
                                    s.player.enhancements.cinema.ambient_glow = on;
                                });
                            },
                        ))
                        .child(view().flex_row().flex_wrap().gap_1().children(
                            CINEMA_BACKDROP_PRESETS.into_iter().map(move |(label, hex)| {
                                let is_cur = move || {
                                    store.settings.with(|s| {
                                        s.player
                                            .enhancements
                                            .cinema
                                            .backdrop_hex
                                            .eq_ignore_ascii_case(hex)
                                    })
                                };
                                button()
                                    .accessibility_label(SharedString::from(format!(
                                        "Cinema backdrop {label}"
                                    )))
                                    .selected(is_cur)
                                    .on_press(move || {
                                        store.update_settings(|s| {
                                            s.player.enhancements.cinema.backdrop_hex =
                                                hex.to_owned();
                                        });
                                    })
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .min_h(px(28.0))
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(move || {
                                        if is_cur() {
                                            theme().primary
                                        } else {
                                            theme().border
                                        }
                                    })
                                    .bg(move || {
                                        if is_cur() {
                                            theme().primary.opacity(0.14)
                                        } else {
                                            theme().secondary
                                        }
                                    })
                                    .hover(|s| s.bg(move || theme().accent))
                                    .child(
                                        view()
                                            .w(px(12.0))
                                            .h(px(12.0))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(move || theme().border)
                                            .bg(adaptive_color_from_hex(hex, 1.0)),
                                    )
                                    .child(
                                        text(label)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || theme().foreground),
                                    )
                            }),
                        ))
                        .child(
                            view()
                                .w(px(250.0))
                                .gap_1()
                                .child(
                                    text(move || {
                                        let pct = (store.settings.with(|s| {
                                            s.player.enhancements.cinema.backdrop_opacity
                                        }) * 100.0)
                                            .round() as u32;
                                        SharedString::from(format!("Backdrop opacity: {pct}%"))
                                    })
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground),
                                )
                                .child(ui_slider(
                                    move || {
                                        f64::from(store.settings.with(|s| {
                                            s.player.enhancements.cinema.backdrop_opacity
                                        }))
                                    },
                                    0.0,
                                    0.95,
                                    0.01,
                                    "Cinema backdrop opacity",
                                    move |v| {
                                        store.update_settings(|s| {
                                            s.player.enhancements.cinema.backdrop_opacity =
                                                (v as f32).clamp(0.0, 0.95);
                                        });
                                    },
                                )),
                        ),
                )
                // Live Mini-Player Dimmed Backdrop Preview Card
                .child(
                    view()
                        .w(px(320.0))
                        .gap_1()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(move || store.tr("cinema.preview_title"))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(
                                    text(move || {
                                        let pct = (store.settings.with(|s| {
                                            s.player.enhancements.cinema.backdrop_opacity
                                        }) * 100.0)
                                            .round() as u32;
                                        SharedString::from(format!("{pct}% dim"))
                                    })
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground),
                                ),
                        )
                        .child(
                            view()
                                .relative()
                                .w(px(320.0))
                                .h(px(168.0))
                                .rounded_xl()
                                .overflow_hidden()
                                .border_1()
                                .border_color(move || theme().border)
                                .bg(move || theme().background)
                                // Simulated underlying Watch stage frame so live opacity dimming is unmistakable
                                .child(
                                    view()
                                        .w_full()
                                        .h_full()
                                        .p_2()
                                        .gap_2()
                                        .child(
                                            view()
                                                .w_full()
                                                .h(px(14.0))
                                                .rounded_full()
                                                .bg(move || theme().secondary),
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .flex_row()
                                                .gap_2()
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .h_full()
                                                        .rounded_md()
                                                        .bg(move || theme().muted),
                                                )
                                                .child(
                                                    view()
                                                        .w(px(64.0))
                                                        .h_full()
                                                        .gap_1()
                                                        .child(
                                                            view()
                                                                .w_full()
                                                                .h(px(34.0))
                                                                .rounded_sm()
                                                                .bg(move || theme().secondary),
                                                        )
                                                        .child(
                                                            view()
                                                                .w_full()
                                                                .h(px(34.0))
                                                                .rounded_sm()
                                                                .bg(move || theme().secondary),
                                                        )
                                                        .child(
                                                            view()
                                                                .w_full()
                                                                .flex_1()
                                                                .rounded_sm()
                                                                .bg(move || theme().secondary),
                                                        ),
                                                ),
                                        ),
                                )
                                // Live dimmed backdrop scrim layer
                                .child(
                                    view().absolute().inset_0().bg(move || {
                                        let (hex, opacity) = store.settings.with(|s| {
                                            (
                                                s.player.enhancements.cinema.backdrop_hex.clone(),
                                                s.player.enhancements.cinema.backdrop_opacity,
                                            )
                                        });
                                        adaptive_color_from_hex(&hex, opacity)
                                    }),
                                )
                                // Undimmed centered 16:9 mini-player stage
                                .child(
                                    view()
                                        .absolute()
                                        .inset_0()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            view()
                                                .w(px(192.0))
                                                .h(px(108.0))
                                                .rounded_lg()
                                                .overflow_hidden()
                                                .border_2()
                                                .border_color(move || {
                                                    if store.settings.with(|s| {
                                                        s.player.enhancements.cinema.ambient_glow
                                                    }) {
                                                        theme().primary.opacity(0.78)
                                                    } else {
                                                        theme()
                                                            .color("hud-foreground")
                                                            .unwrap_or_else(|| theme().border)
                                                            .opacity(0.22)
                                                    }
                                                })
                                                .bg(move || {
                                                    theme()
                                                        .color("video-stage")
                                                        .unwrap_or_else(|| theme().foreground)
                                                })
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    view()
                                                        .w(px(36.0))
                                                        .h(px(36.0))
                                                        .rounded_full()
                                                        .items_center()
                                                        .justify_center()
                                                        .bg(move || {
                                                            theme()
                                                                .color("hud-foreground")
                                                                .unwrap_or_else(|| {
                                                                    theme().background
                                                                })
                                                                .opacity(0.16)
                                                        })
                                                        .child(icon_svg(
                                                            IconId::Play,
                                                            palette_fn,
                                                            "hud-foreground",
                                                            16.0,
                                                        )),
                                                )
                                                .child(
                                                    view()
                                                        .absolute()
                                                        .bottom_0()
                                                        .left_0()
                                                        .right_0()
                                                        .h(px(4.0))
                                                        .bg(move || {
                                                            theme()
                                                                .color("progress-track")
                                                                .unwrap_or_else(|| theme().muted)
                                                        })
                                                        .child(
                                                            view()
                                                                .h_full()
                                                                .w(relative(0.58))
                                                                .bg(move || {
                                                                    theme()
                                                                        .color("progress-watched")
                                                                        .unwrap_or_else(|| {
                                                                            theme().primary
                                                                        })
                                                                }),
                                                        ),
                                                ),
                                        ),
                                ),
                        ),
                ),
        )
}

const SUBTITLE_TEXT_COLOR_SWATCHES: [(&str, &str); 6] = [
    ("White", "#FFFFFF"),
    ("Yellow", "#FFD84D"),
    ("Cream", "#FFF4D6"),
    ("Cyan", "#7CE8FF"),
    ("Mint", "#9CF5B5"),
    ("Amber", "#FDBA74"),
];

const SUBTITLE_OUTLINE_COLOR_SWATCHES: [(&str, &str); 4] = [
    ("Black", "#000000"),
    ("Slate", "#0F172A"),
    ("Indigo", "#1E1B4B"),
    ("Espresso", "#3F1D0D"),
];

const SUBTITLE_BOX_COLOR_SWATCHES: [(&str, &str); 3] = [
    ("Black", "#000000"),
    ("Cinema", "#090D16"),
    ("Charcoal", "#18181B"),
];

fn render_language_picker_card(store: AppStore) -> impl IntoElement {
    let lang_search: Signal<String> = signal(String::new());

    ui_surface()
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
                            text("Interface Language & Drop-In Locale Packs")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("56+ built-in + unlimited drop-in packs. Switches every label and LTR/RTL layout direction live without restart.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(dynamic(move || {
                    let _rev = store.locale_catalog_rev.get();
                    let active = store.locale.get();
                    let locales: Vec<LocaleMeta> = available_locales();
                    let external_count = locales.iter().filter(|m| m.is_external).count();
                    let count_label = if external_count > 0 {
                        format!("{} languages ({external_count} external)", locales.len())
                    } else {
                        format!("{} languages", locales.len())
                    };
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(ui_badge(
                            SharedString::from(format!(
                                "{} ({})",
                                active.native_label(),
                                active.tag()
                            )),
                            BadgeTone::Primary,
                        ))
                        .child(ui_badge(SharedString::from(count_label), BadgeTone::Neutral))
                })),
        )
        // Quick action row: System auto-detect + external drop-in JSON pack management
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(ui_pill_toggle(
                    "Auto (System)",
                    move || {
                        if store.locale.get() == UiLocale::System {
                            PillState::Selected
                        } else {
                            PillState::Inactive
                        }
                    },
                    move || store.set_ui_locale(UiLocale::System),
                ))
                .child(ui_button(
                    "Import .json Pack...",
                    ButtonVariant::Primary,
                    ControlSize::Xs,
                    move || store.import_external_locale_pack_dialog(),
                ))
                .child(ui_button(
                    "Export Template (en.json)",
                    ButtonVariant::Secondary,
                    ControlSize::Xs,
                    move || store.export_locale_template_dialog(),
                ))
                .child(ui_button(
                    "Open Locales Folder",
                    ButtonVariant::Outline,
                    ControlSize::Xs,
                    move || store.open_locales_folder(),
                ))
                .child(ui_button(
                    "Reload",
                    ButtonVariant::Ghost,
                    ControlSize::Xs,
                    move || {
                        let loaded = store.refresh_external_locales();
                        store.show_transient_toast(
                            format!("Reloaded locale catalog ({loaded} external packs)."),
                            std::time::Duration::from_secs(3),
                        );
                    },
                )),
        )
        // Live search input filtering by BCP-47 tag, native name, or English name
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    ui_input(
                        lang_search,
                        "Search languages by native script, English name, or BCP-47 tag (e.g. ar, es, ja, zh-CN)..."
                            .to_owned(),
                        move |raw| {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                return;
                            }
                            let q = trimmed.to_ascii_lowercase();
                            let locales: Vec<LocaleMeta> = available_locales();
                            if let Some(found) = locales.iter().find(|m| {
                                m.tag.eq_ignore_ascii_case(trimmed)
                                    || m.english_name.to_ascii_lowercase() == q
                                    || m.native_name.to_ascii_lowercase() == q
                            }) {
                                store.set_ui_locale(UiLocale::from_tag(&found.tag));
                            }
                        },
                    )
                    .flex_1(),
                )
                .child(dynamic(move || {
                    let query = lang_search.get();
                    if query.trim().is_empty() {
                        return None;
                    }
                    Some(ui_button(
                        "Clear",
                        ButtonVariant::Ghost,
                        ControlSize::Xs,
                        move || lang_search.set(String::new()),
                    ))
                })),
        )
        // Bounded scrollable grid of clickable locale cards
        .child(
            scroll()
                .max_h(px(220.0))
                .rounded_lg()
                .overflow_hidden()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().background)
                .child(dynamic(move || {
                    let _rev = store.locale_catalog_rev.get();
                    let active_locale = store.locale.get();
                    let is_system = active_locale == UiLocale::System;
                    let query = lang_search.get().trim().to_ascii_lowercase();
                    let all_locales: Vec<LocaleMeta> = available_locales();

                    let mut grid = view().p_2().flex_row().flex_wrap().gap_2();
                    let mut matched_count = 0usize;

                    for meta in all_locales {
                        if !query.is_empty()
                            && !meta.tag.to_ascii_lowercase().contains(&query)
                            && !meta.native_name.to_ascii_lowercase().contains(&query)
                            && !meta.english_name.to_ascii_lowercase().contains(&query)
                        {
                            continue;
                        }
                        matched_count += 1;
                        let target_locale = UiLocale::from_tag(&meta.tag);
                        let is_selected = !is_system
                            && (active_locale == target_locale
                                || active_locale.tag().eq_ignore_ascii_case(&meta.tag));
                        let tag_for_press = meta.tag.clone();
                        let a11y_label = format!(
                            "Select language {} ({}, {})",
                            meta.native_name, meta.english_name, meta.tag
                        );
                        let coverage_badge = (meta.is_external && meta.total_keys > 0).then(|| {
                            format!("{}/{}", meta.translated_keys, meta.total_keys)
                        });

                        grid = grid.child(
                            button()
                                .accessibility_label(SharedString::from(a11y_label))
                                .selected(is_selected)
                                .on_press(move || {
                                    store.set_ui_locale(UiLocale::from_tag(&tag_for_press));
                                })
                                .w(px(186.0))
                                .p_2()
                                .gap_1()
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
                                        theme().primary.opacity(0.12)
                                    } else {
                                        theme().card
                                    }
                                })
                                .hover(move |s| {
                                    s.bg(move || {
                                        if is_selected {
                                            theme().primary.opacity(0.16)
                                        } else {
                                            theme().accent
                                        }
                                    })
                                })
                                .focus_visible(|s| {
                                    s.outline(px(2.0)).outline_color(move || theme().ring)
                                })
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            text(SharedString::from(meta.native_name))
                                                .flex_1()
                                                .truncate()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            is_selected
                                                .then(|| ui_badge("Active", BadgeTone::Primary)),
                                        ),
                                )
                                .child(
                                    text(SharedString::from(meta.english_name))
                                        .w_full()
                                        .truncate()
                                        .text_xs()
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(ui_badge(
                                            SharedString::from(meta.tag),
                                            BadgeTone::Neutral,
                                        ))
                                        .child(
                                            meta.is_rtl
                                                .then(|| ui_badge("RTL", BadgeTone::Primary)),
                                        )
                                        .child(
                                            meta.is_external
                                                .then(|| ui_badge("External", BadgeTone::Success)),
                                        )
                                        .child(coverage_badge.map(|cov| {
                                            ui_badge(SharedString::from(cov), BadgeTone::Neutral)
                                        })),
                                ),
                        );
                    }

                    if matched_count == 0 {
                        grid = grid.child(
                            text("No language matched that filter. Drop a <tag>.json file into your locales folder or click Import .json Pack...")
                                .text_xs()
                                .p_2()
                                .text_color(move || theme().muted_foreground),
                        );
                    }

                    grid
                })),
        )
}

fn subtitle_slider_cell(
    title: &'static str,
    value_label: impl Fn() -> SharedString + Copy + 'static,
    value: impl Fn() -> f64 + Copy + 'static,
    (min, max, step): (f64, f64, f64),
    a11y_label: &'static str,
    on_change: impl Fn(f64) + 'static,
) -> impl IntoElement {
    view()
        .min_w(px(220.0))
        .flex_1()
        .gap_1()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    text(title)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().card_foreground),
                )
                .child(
                    text(value_label)
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(ui_slider(value, min, max, step, a11y_label, on_change))
}

fn subtitle_color_swatch_row(
    title: &'static str,
    swatches: &'static [(&'static str, &'static str)],
    current_hex: impl Fn() -> String + Copy + 'static,
    on_select: impl Fn(&'static str) + Copy + 'static,
) -> impl IntoElement {
    view()
        .gap_1()
        .child(
            text(title)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().card_foreground),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .children(swatches.iter().copied().map(move |(name, hex)| {
                    let is_cur = move || current_hex().eq_ignore_ascii_case(hex);
                    button()
                        .accessibility_label(SharedString::from(format!("{title}: {name} ({hex})")))
                        .selected(is_cur)
                        .on_press(move || on_select(hex))
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .min_h(px(26.0))
                        .px_2()
                        .py(px(3.0))
                        .rounded_full()
                        .border_1()
                        .border_color(move || {
                            if is_cur() {
                                theme().primary
                            } else {
                                theme().border
                            }
                        })
                        .bg(move || {
                            if is_cur() {
                                theme().primary.opacity(0.14)
                            } else {
                                theme().secondary
                            }
                        })
                        .hover(|s| s.bg(move || theme().accent))
                        .child(
                            view()
                                .w(px(12.0))
                                .h(px(12.0))
                                .rounded_full()
                                .border_1()
                                .border_color(move || theme().border)
                                .bg(adaptive_color_from_hex(hex, 1.0)),
                        )
                        .child(
                            text(name)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        )
                })),
        )
}

fn render_subtitle_studio_card(store: AppStore) -> impl IntoElement {
    let sub_font_search: Signal<String> = signal(String::new());
    let show_dual_preview: Signal<bool> = signal(true);
    let installed_fonts: Signal<Vec<String>> = signal(if store.is_in_memory {
        vec![
            "Arial".to_owned(),
            "Calibri".to_owned(),
            "Georgia".to_owned(),
            "Inter".to_owned(),
            "Segoe UI".to_owned(),
            "Times New Roman".to_owned(),
            "Verdana".to_owned(),
        ]
    } else {
        Vec::new()
    });
    let fonts_loading: Signal<bool> = signal(!store.is_in_memory);

    if !store.is_in_memory {
        store.spawn_on_root(async move {
            let loaded = blocking(list_installed_system_fonts)
                .await
                .unwrap_or_default();
            installed_fonts.set(loaded);
            fonts_loading.set(false);
        });
    }

    ui_surface()
        .gap_3()
        // Header + Reset Studio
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
                            text("Subtitle Studio & Dual Subtitles")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("Live libmpv subtitle styling: system font, bold/italic, colors, outline, shadow, blur, box backdrop, dual-subtitle placement, timing sync, and ASS override.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(ui_pill_toggle(
                            "Dual Line Preview",
                            move || {
                                if show_dual_preview.get() {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || show_dual_preview.update(|v| *v = !*v),
                        ))
                        .child(ui_button(
                            "Reset Studio",
                            ButtonVariant::Outline,
                            ControlSize::Xs,
                            move || store.reset_subtitle_style(),
                        )),
                ),
        )
        // Live Visual 16:9-feel Subtitle Preview Stage
        .child(dynamic(move || {
            let (st, scale_pct) = store.settings.with(|s| {
                (
                    s.player.subtitle_style.clone(),
                    s.player.caption_font_scale_percent,
                )
            });
            let dual_on = show_dual_preview.get();
            let preview_pt =
                ((f32::from(st.font_size) * (f32::from(scale_pct) / 100.0)) * 0.34).clamp(11.0, 28.0);
            let secondary_pt = (preview_pt * 0.78).clamp(10.0, 20.0);
            let primary_top_px = (f32::from(st.vertical_pos_percent) / 100.0) * 86.0 + 6.0;
            let secondary_top_px = (f32::from(st.secondary_pos_percent) / 100.0) * 90.0 + 4.0;
            let margin_x_px = (f32::from(st.margin_x) * 0.24).clamp(8.0, 44.0);

            let text_col = adaptive_color_from_hex(
                &st.text_color_hex,
                (f32::from(st.text_opacity) / 100.0).clamp(0.2, 1.0),
            );

            let mut primary_txt = text("The quick brown fox jumps over the lazy dog.")
                .text_size(px(preview_pt))
                .font_weight(if st.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(text_col);
            if st.italic {
                primary_txt = primary_txt.italic();
            }
            if let Some(ref fam) = st.font_family {
                primary_txt = primary_txt.font_family(SharedString::from(fam.clone()));
            }
            if st.letter_spacing.abs() > 0.01 {
                primary_txt =
                    primary_txt.letter_spacing(px((st.letter_spacing * 0.45).clamp(-1.0, 4.5)));
            }
            primary_txt = match st.align_x {
                SubtitleAlignX::Left => primary_txt.text_left(),
                SubtitleAlignX::Center => primary_txt.text_center(),
                SubtitleAlignX::Right => primary_txt.text_right(),
            };
            if st.shadow_offset > 0.1 && st.shadow_opacity > 0 {
                let shadow_col = adaptive_color_from_hex(
                    &st.shadow_color_hex,
                    (f32::from(st.shadow_opacity) / 100.0).clamp(0.0, 1.0),
                );
                primary_txt = if st.shadow_offset >= 3.5 {
                    primary_txt.text_shadow_lg()
                } else if st.shadow_offset >= 1.5 {
                    primary_txt.text_shadow_md()
                } else {
                    primary_txt.text_shadow_sm()
                }
                .text_shadow_color(shadow_col);
            }

            let mut primary_box = view().px_3().py_1().rounded_md();
            match st.border_style {
                SubtitleBorderStyle::OpaqueBox => {
                    let alpha = (f32::from(st.background_opacity) / 100.0).clamp(0.0, 1.0);
                    primary_box = primary_box
                        .rounded_lg()
                        .bg(adaptive_color_from_hex(&st.background_color_hex, alpha));
                    if st.border_size > 0.1 && st.border_opacity > 0 {
                        primary_box = primary_box
                            .border(px((st.border_size * 0.35).clamp(0.5, 2.5)))
                            .border_color(adaptive_color_from_hex(
                                &st.border_color_hex,
                                f32::from(st.border_opacity) / 100.0,
                            ));
                    }
                }
                SubtitleBorderStyle::BackgroundBox => {
                    let alpha = (f32::from(st.background_opacity) / 100.0).clamp(0.0, 1.0);
                    primary_box = primary_box
                        .px_4()
                        .py_2()
                        .rounded_sm()
                        .bg(adaptive_color_from_hex(&st.background_color_hex, alpha));
                    if st.border_size > 0.1 && st.border_opacity > 0 {
                        primary_box = primary_box
                            .border(px((st.border_size * 0.35).clamp(0.5, 2.5)))
                            .border_color(adaptive_color_from_hex(
                                &st.border_color_hex,
                                f32::from(st.border_opacity) / 100.0,
                            ));
                    }
                }
                SubtitleBorderStyle::OutlineAndShadow => {
                    if st.background_opacity > 0 {
                        primary_box = primary_box.bg(adaptive_color_from_hex(
                            &st.background_color_hex,
                            f32::from(st.background_opacity) / 100.0,
                        ));
                    }
                    if st.border_size > 0.1 && st.border_opacity > 0 {
                        primary_box = primary_box
                            .border(px((st.border_size * 0.4).clamp(0.5, 2.8)))
                            .border_color(adaptive_color_from_hex(
                                &st.border_color_hex,
                                (f32::from(st.border_opacity) / 100.0) * 0.85,
                            ));
                    }
                }
            }

            let mut primary_row = view()
                .absolute()
                .left_0()
                .right_0()
                .top(px(primary_top_px))
                .px(px(margin_x_px));
            primary_row = match st.align_x {
                SubtitleAlignX::Left => primary_row.items_start(),
                SubtitleAlignX::Center => primary_row.items_center(),
                SubtitleAlignX::Right => primary_row.items_end(),
            };

            let mut secondary_txt = text("Secondary dual subtitle track (2nd language)")
                .text_size(px(secondary_pt))
                .text_color(adaptive_color_from_hex("#E2E8F0", 0.86));
            if st.italic {
                secondary_txt = secondary_txt.italic();
            }
            if let Some(ref fam) = st.font_family {
                secondary_txt = secondary_txt.font_family(SharedString::from(fam.clone()));
            }
            let mut secondary_row = view()
                .absolute()
                .left_0()
                .right_0()
                .top(px(secondary_top_px))
                .px(px(margin_x_px));
            secondary_row = match st.align_x {
                SubtitleAlignX::Left => secondary_row.items_start(),
                SubtitleAlignX::Center => secondary_row.items_center(),
                SubtitleAlignX::Right => secondary_row.items_end(),
            };

            let font_badge = st
                .font_family
                .clone()
                .unwrap_or_else(|| "System Default".to_owned());

            view()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(ui_badge(
                            SharedString::from(st.preset.display_name()),
                            BadgeTone::Primary,
                        ))
                        .child(ui_badge(SharedString::from(font_badge), BadgeTone::Neutral))
                        .child(ui_badge(
                            SharedString::from(format!("{} pt", st.font_size)),
                            BadgeTone::Neutral,
                        ))
                        .child(st.bold.then(|| ui_badge("Bold", BadgeTone::Neutral)))
                        .child(st.italic.then(|| ui_badge("Italic", BadgeTone::Primary)))
                        .child(ui_badge(
                            SharedString::from(st.border_style.display_name()),
                            BadgeTone::Neutral,
                        ))
                        .child(ui_badge(
                            SharedString::from(format!("ASS: {}", st.ass_override.display_name())),
                            BadgeTone::Neutral,
                        )),
                )
                .child(
                    view()
                        .relative()
                        .w_full()
                        .h(px(136.0))
                        .rounded_xl()
                        .overflow_hidden()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(adaptive_color_from_hex("#090d16", 1.0))
                        // Subtle horizon strip evoking a dark cinema frame
                        .child(
                            view()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(px(58.0))
                                .h(px(28.0))
                                .bg(adaptive_color_from_hex("#1e293b", 0.34)),
                        )
                        .child(
                            view()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(50.0))
                                .bg(adaptive_color_from_hex("#020617", 0.52)),
                        )
                        // Dual secondary subtitle track preview
                        .child(dual_on.then(|| {
                            secondary_row.child(
                                view()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .bg(adaptive_color_from_hex("#000000", 0.42))
                                    .child(secondary_txt),
                            )
                        }))
                        // Primary live-styled subtitle preview
                        .child(primary_row.child(primary_box.child(primary_txt))),
                )
        }))
        // 6 Curated Style Presets
        .child(
            view()
                .gap_1()
                .child(
                    text("Curated Style Presets")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(view().flex_row().flex_wrap().gap_1().children(
                    SubtitleStylePreset::ALL.into_iter().map(move |preset| {
                        ui_pill_toggle(
                            preset.display_name(),
                            move || {
                                if store
                                    .settings
                                    .with(|s| s.player.subtitle_style.preset == preset)
                                {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || store.apply_subtitle_style_preset(preset),
                        )
                    }),
                )),
        )
        .child(ui_separator())
        // Searchable Installed System Font Picker for Subtitles
        .child(
            view()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text("Subtitle Font Family")
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(ui_pill_toggle(
                                    "System Default",
                                    move || {
                                        if store
                                            .settings
                                            .with(|s| s.player.subtitle_style.font_family.is_none())
                                        {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || store.update_subtitle_style(|st| st.font_family = None),
                                ))
                                .child(dynamic(move || {
                                    let count = installed_fonts.with(Vec::len);
                                    let busy = fonts_loading.get();
                                    ui_badge(
                                        if busy {
                                            "Scanning fonts...".to_owned()
                                        } else {
                                            format!("{count} fonts")
                                        },
                                        BadgeTone::Neutral,
                                    )
                                })),
                        ),
                )
                .child(
                    ui_input(
                        sub_font_search,
                        "Search installed system fonts for subtitles (or type a font name and press Enter)..."
                            .to_owned(),
                        move |raw| {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                store.update_subtitle_style(|st| st.font_family = None);
                            } else {
                                let owned = trimmed.to_owned();
                                store.update_subtitle_style(|st| st.font_family = Some(owned));
                            }
                        },
                    )
                    .w_full(),
                )
                .child(
                    scroll()
                        .max_h(px(140.0))
                        .rounded_lg()
                        .overflow_hidden()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().background)
                        .child(dynamic(move || {
                            let query = sub_font_search.get().trim().to_ascii_lowercase();
                            let current = store
                                .settings
                                .with(|s| s.player.subtitle_style.font_family.clone());
                            let all = installed_fonts.get();
                            let mut list = view().p_2().gap_1();

                            let is_sys_default = current.is_none();
                            if query.is_empty() || "system default".contains(&query) {
                                list = list.child(
                                    button()
                                        .on_press(move || {
                                            store.update_subtitle_style(|st| st.font_family = None);
                                        })
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .px_3()
                                        .py_1()
                                        .rounded_md()
                                        .bg(move || {
                                            if is_sys_default {
                                                theme().accent
                                            } else {
                                                AdaptiveColor::TRANSPARENT
                                            }
                                        })
                                        .hover(|s| s.bg(move || theme().accent))
                                        .child(
                                            text("System Default (Player Sans)")
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            is_sys_default
                                                .then(|| ui_badge("Active", BadgeTone::Primary)),
                                        ),
                                );
                            }

                            let mut shown = 0usize;
                            let max_visible = if query.is_empty() { 120 } else { 200 };
                            for fam in &all {
                                if !query.is_empty() && !fam.to_ascii_lowercase().contains(&query) {
                                    continue;
                                }
                                if shown >= max_visible {
                                    break;
                                }
                                shown += 1;
                                let is_selected = current
                                    .as_deref()
                                    .is_some_and(|c| c.eq_ignore_ascii_case(fam));
                                let fam_apply = fam.clone();
                                let fam_preview = SharedString::from(fam.clone());
                                list = list.child(
                                    button()
                                        .on_press(move || {
                                            let next = fam_apply.clone();
                                            store.update_subtitle_style(|st| {
                                                st.font_family = Some(next);
                                            });
                                        })
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .px_3()
                                        .py_1()
                                        .rounded_md()
                                        .bg(move || {
                                            if is_selected {
                                                theme().accent
                                            } else {
                                                AdaptiveColor::TRANSPARENT
                                            }
                                        })
                                        .hover(|s| s.bg(move || theme().accent))
                                        .child(
                                            text(fam_preview.clone())
                                                .font_family(fam_preview)
                                                .text_sm()
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            is_selected
                                                .then(|| ui_badge("Active", BadgeTone::Primary)),
                                        ),
                                );
                            }

                            if shown == 0 && !query.is_empty() {
                                list = list.child(
                                    text("No installed font matched. Press Enter above to apply the typed font family name.")
                                        .text_xs()
                                        .px_3()
                                        .py_1()
                                        .text_color(move || theme().muted_foreground),
                                );
                            }

                            list
                        })),
                ),
        )
        .child(ui_separator())
        // Typography & Color Controls
        .child(
            view()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.subtitle_style.bold),
                            "Bold Text",
                            move |on| store.update_subtitle_style(|st| st.bold = on),
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.subtitle_style.italic),
                            "Italic Style",
                            move |on| store.update_subtitle_style(|st| st.italic = on),
                        )),
                )
                .child(subtitle_color_swatch_row(
                    "Text Color",
                    &SUBTITLE_TEXT_COLOR_SWATCHES,
                    move || {
                        store
                            .settings
                            .with(|s| s.player.subtitle_style.text_color_hex.clone())
                    },
                    move |hex| {
                        store.update_subtitle_style(|st| st.text_color_hex = hex.to_owned());
                    },
                ))
                .child(subtitle_color_swatch_row(
                    "Outline Color",
                    &SUBTITLE_OUTLINE_COLOR_SWATCHES,
                    move || {
                        store
                            .settings
                            .with(|s| s.player.subtitle_style.border_color_hex.clone())
                    },
                    move |hex| {
                        store.update_subtitle_style(|st| st.border_color_hex = hex.to_owned());
                    },
                ))
                .child(subtitle_color_swatch_row(
                    "Background Box Color",
                    &SUBTITLE_BOX_COLOR_SWATCHES,
                    move || {
                        store
                            .settings
                            .with(|s| s.player.subtitle_style.background_color_hex.clone())
                    },
                    move |hex| {
                        store.update_subtitle_style(|st| st.background_color_hex = hex.to_owned());
                    },
                ))
                // 9 Typography, Outline, Shadow, Blur, Box & Spacing Sliders
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_3()
                        .child(subtitle_slider_cell(
                            "Font Size",
                            move || {
                                SharedString::from(format!(
                                    "{} pt",
                                    store.settings.with(|s| s.player.subtitle_style.font_size)
                                ))
                            },
                            move || {
                                f64::from(
                                    store.settings.with(|s| s.player.subtitle_style.font_size),
                                )
                            },
                            (16.0, 96.0, 1.0),
                            "Subtitle font size",
                            move |v| {
                                let size = (v.round() as u16).clamp(16, 96);
                                store.update_subtitle_style(|st| st.font_size = size);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Text Opacity",
                            move || {
                                SharedString::from(format!(
                                    "{}%",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.text_opacity)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.text_opacity),
                                )
                            },
                            (20.0, 100.0, 5.0),
                            "Subtitle text opacity",
                            move |v| {
                                let op = (v.round() as u8).clamp(20, 100);
                                store.update_subtitle_style(|st| st.text_opacity = op);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Outline Width",
                            move || {
                                SharedString::from(format!(
                                    "{:.1} px",
                                    store.settings.with(|s| s.player.subtitle_style.border_size)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.border_size),
                                )
                            },
                            (0.0, 8.0, 0.2),
                            "Subtitle outline width",
                            move |v| {
                                let w = (((v * 5.0).round() / 5.0) as f32).clamp(0.0, 8.0);
                                store.update_subtitle_style(|st| st.border_size = w);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Outline Opacity",
                            move || {
                                SharedString::from(format!(
                                    "{}%",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.border_opacity)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.border_opacity),
                                )
                            },
                            (0.0, 100.0, 5.0),
                            "Subtitle outline opacity",
                            move |v| {
                                let op = (v.round() as u8).clamp(0, 100);
                                store.update_subtitle_style(|st| st.border_opacity = op);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Shadow Depth",
                            move || {
                                SharedString::from(format!(
                                    "{:.1} px",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.shadow_offset)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.shadow_offset),
                                )
                            },
                            (0.0, 8.0, 0.2),
                            "Subtitle shadow depth",
                            move |v| {
                                let depth = (((v * 5.0).round() / 5.0) as f32).clamp(0.0, 8.0);
                                store.update_subtitle_style(|st| st.shadow_offset = depth);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Shadow Opacity",
                            move || {
                                SharedString::from(format!(
                                    "{}%",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.shadow_opacity)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.shadow_opacity),
                                )
                            },
                            (0.0, 100.0, 5.0),
                            "Subtitle shadow opacity",
                            move |v| {
                                let op = (v.round() as u8).clamp(0, 100);
                                store.update_subtitle_style(|st| st.shadow_opacity = op);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Edge Blur",
                            move || {
                                SharedString::from(format!(
                                    "{:.1}",
                                    store.settings.with(|s| s.player.subtitle_style.blur)
                                ))
                            },
                            move || {
                                f64::from(store.settings.with(|s| s.player.subtitle_style.blur))
                            },
                            (0.0, 10.0, 0.2),
                            "Subtitle edge blur",
                            move |v| {
                                let blur = (((v * 5.0).round() / 5.0) as f32).clamp(0.0, 10.0);
                                store.update_subtitle_style(|st| st.blur = blur);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Box Opacity",
                            move || {
                                SharedString::from(format!(
                                    "{}%",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.background_opacity)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.background_opacity),
                                )
                            },
                            (0.0, 100.0, 5.0),
                            "Subtitle box opacity",
                            move |v| {
                                let op = (v.round() as u8).clamp(0, 100);
                                store.set_subtitle_background_opacity(op);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Letter Spacing",
                            move || {
                                SharedString::from(format!(
                                    "{:+.1}",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.letter_spacing)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.letter_spacing),
                                )
                            },
                            (-2.0, 10.0, 0.2),
                            "Subtitle letter spacing",
                            move |v| {
                                let sp = (((v * 5.0).round() / 5.0) as f32).clamp(-2.0, 10.0);
                                store.update_subtitle_style(|st| st.letter_spacing = sp);
                            },
                        )),
                ),
        )
        .child(ui_separator())
        // Layout, Dual Subtitles & ASS Override Controls
        .child(
            view()
                .gap_3()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_4()
                        .child(
                            view()
                                .gap_1()
                                .child(
                                    text("Border Style")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(view().flex_row().flex_wrap().gap_1().children(
                                    SubtitleBorderStyle::ALL.into_iter().map(move |mode| {
                                        ui_pill_toggle(
                                            mode.display_name(),
                                            move || {
                                                if store.settings.with(|s| {
                                                    s.player.subtitle_style.border_style == mode
                                                }) {
                                                    PillState::Selected
                                                } else {
                                                    PillState::Inactive
                                                }
                                            },
                                            move || store.set_subtitle_border_style(mode),
                                        )
                                    }),
                                )),
                        )
                        .child(
                            view()
                                .gap_1()
                                .child(
                                    text("Horizontal Align")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(view().flex_row().flex_wrap().gap_1().children(
                                    SubtitleAlignX::ALL.into_iter().map(move |align| {
                                        ui_pill_toggle(
                                            align.display_name(),
                                            move || {
                                                if store.settings.with(|s| {
                                                    s.player.subtitle_style.align_x == align
                                                }) {
                                                    PillState::Selected
                                                } else {
                                                    PillState::Inactive
                                                }
                                            },
                                            move || store.set_subtitle_align_x(align),
                                        )
                                    }),
                                )),
                        )
                        .child(
                            view()
                                .gap_1()
                                .child(
                                    text("Vertical Anchor")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().card_foreground),
                                )
                                .child(view().flex_row().flex_wrap().gap_1().children(
                                    SubtitleAlignY::ALL.into_iter().map(move |align| {
                                        ui_pill_toggle(
                                            align.display_name(),
                                            move || {
                                                if store.settings.with(|s| {
                                                    s.player.subtitle_style.align_y == align
                                                }) {
                                                    PillState::Selected
                                                } else {
                                                    PillState::Inactive
                                                }
                                            },
                                            move || store.set_subtitle_align_y(align),
                                        )
                                    }),
                                )),
                        ),
                )
                .child(
                    view()
                        .gap_1()
                        .child(
                            text("ASS Override Mode (Embedded ASS/SSA Scripts)")
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(view().flex_row().flex_wrap().gap_1().children(
                            SubtitleAssOverride::ALL.into_iter().map(move |mode| {
                                ui_pill_toggle(
                                    mode.display_name(),
                                    move || {
                                        if store.settings.with(|s| {
                                            s.player.subtitle_style.ass_override == mode
                                        }) {
                                            PillState::Selected
                                        } else {
                                            PillState::Inactive
                                        }
                                    },
                                    move || store.set_subtitle_ass_override(mode),
                                )
                            }),
                        )),
                )
                // Positioning, Margins & Dual Timing Sync Sliders
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_3()
                        .child(subtitle_slider_cell(
                            "Primary Vertical Position",
                            move || {
                                SharedString::from(format!(
                                    "{}%",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.vertical_pos_percent)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.vertical_pos_percent),
                                )
                            },
                            (0.0, 100.0, 1.0),
                            "Primary subtitle vertical position",
                            move |v| {
                                let pos = (v.round() as u8).clamp(0, 100);
                                store.update_subtitle_style(|st| st.vertical_pos_percent = pos);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Dual Secondary Position",
                            move || {
                                SharedString::from(format!(
                                    "{}%",
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.secondary_pos_percent)
                                ))
                            },
                            move || {
                                f64::from(
                                    store
                                        .settings
                                        .with(|s| s.player.subtitle_style.secondary_pos_percent),
                                )
                            },
                            (0.0, 100.0, 1.0),
                            "Secondary dual subtitle vertical position",
                            move |v| {
                                let pos = (v.round() as u8).clamp(0, 100);
                                store.update_subtitle_style(|st| st.secondary_pos_percent = pos);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Margin X",
                            move || {
                                SharedString::from(format!(
                                    "{} px",
                                    store.settings.with(|s| s.player.subtitle_style.margin_x)
                                ))
                            },
                            move || {
                                f64::from(
                                    store.settings.with(|s| s.player.subtitle_style.margin_x),
                                )
                            },
                            (0.0, 150.0, 5.0),
                            "Subtitle horizontal margin",
                            move |v| {
                                let m = (v.round() as u16).clamp(0, 150);
                                store.update_subtitle_style(|st| st.margin_x = m);
                            },
                        ))
                        .child(subtitle_slider_cell(
                            "Margin Y",
                            move || {
                                SharedString::from(format!(
                                    "{} px",
                                    store.settings.with(|s| s.player.subtitle_style.margin_y)
                                ))
                            },
                            move || {
                                f64::from(
                                    store.settings.with(|s| s.player.subtitle_style.margin_y),
                                )
                            },
                            (0.0, 150.0, 5.0),
                            "Subtitle vertical margin",
                            move |v| {
                                let m = (v.round() as u16).clamp(0, 150);
                                store.update_subtitle_style(|st| st.margin_y = m);
                            },
                        ))
                        .child(
                            view()
                                .min_w(px(220.0))
                                .flex_1()
                                .gap_1()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            text("Primary Timing Sync")
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().card_foreground),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    text(move || {
                                                        let secs = f64::from(
                                                            store.settings.with(|s| {
                                                                s.player.subtitle_delay_ms
                                                            }),
                                                        ) / 1000.0;
                                                        SharedString::from(format!("{secs:+.1} s"))
                                                    })
                                                    .text_xs()
                                                    .tabular_nums()
                                                    .text_color(move || theme().muted_foreground),
                                                )
                                                .child(ui_button(
                                                    "0.0s",
                                                    ButtonVariant::Ghost,
                                                    ControlSize::Xs,
                                                    move || store.reset_subtitle_delay(),
                                                )),
                                        ),
                                )
                                .child(ui_slider(
                                    move || {
                                        f64::from(
                                            store.settings.with(|s| s.player.subtitle_delay_ms),
                                        ) / 1000.0
                                    },
                                    -10.0,
                                    10.0,
                                    0.1,
                                    "Primary subtitle timing sync seconds",
                                    move |secs| {
                                        let ms = ((secs * 1000.0).round() as i32)
                                            .clamp(-10_000, 10_000);
                                        store.update_settings(|s| s.player.subtitle_delay_ms = ms);
                                    },
                                )),
                        )
                        .child(
                            view()
                                .min_w(px(220.0))
                                .flex_1()
                                .gap_1()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            text("Secondary Timing Sync")
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().card_foreground),
                                        )
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    text(move || {
                                                        let secs = f64::from(
                                                            store.settings.with(|s| {
                                                                s.player
                                                                    .subtitle_style
                                                                    .secondary_delay_ms
                                                            }),
                                                        ) / 1000.0;
                                                        SharedString::from(format!("{secs:+.1} s"))
                                                    })
                                                    .text_xs()
                                                    .tabular_nums()
                                                    .text_color(move || theme().muted_foreground),
                                                )
                                                .child(ui_button(
                                                    "0.0s",
                                                    ButtonVariant::Ghost,
                                                    ControlSize::Xs,
                                                    move || {
                                                        store.update_subtitle_style(|st| {
                                                            st.secondary_delay_ms = 0;
                                                        });
                                                    },
                                                )),
                                        ),
                                )
                                .child(ui_slider(
                                    move || {
                                        f64::from(store.settings.with(|s| {
                                            s.player.subtitle_style.secondary_delay_ms
                                        })) / 1000.0
                                    },
                                    -10.0,
                                    10.0,
                                    0.1,
                                    "Secondary subtitle timing sync seconds",
                                    move |secs| {
                                        let ms = ((secs * 1000.0).round() as i32)
                                            .clamp(-10_000, 10_000);
                                        store.update_subtitle_style(|st| {
                                            st.secondary_delay_ms = ms;
                                        });
                                    },
                                )),
                        ),
                )
                // Letterbox Margins & Timing Repair Switches
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.subtitle_style.use_margins),
                            "Use Letterbox Margins",
                            move |on| store.update_subtitle_style(|st| st.use_margins = on),
                        ))
                        .child(ui_switch(
                            move || store.settings.with(|s| s.player.subtitle_style.fix_timing),
                            "Auto-Fix Overlapping Timing",
                            move |on| store.update_subtitle_style(|st| st.fix_timing = on),
                        )),
                ),
        )
}

fn whisper_tier_pill_label(tier: WhisperModelTier) -> &'static str {
    match tier {
        WhisperModelTier::Tiny => "Tiny (~75 MB)",
        WhisperModelTier::Base => "Base (~142 MB)",
        WhisperModelTier::Small => "Small (~466 MB)",
        WhisperModelTier::Medium => "Medium (~1.5 GB)",
        WhisperModelTier::LargeV3Turbo => "Large v3 Turbo (~1.6 GB)",
    }
}

fn render_whisper_pack_card(store: AppStore) -> impl IntoElement {
    if !store.is_in_memory && store.whisper_status.get_untracked().is_none() {
        let packs_dir = store.packs_dir.with(|d| d.clone());
        store.spawn_on_root(async move {
            if let Ok(status) = blocking(move || inspect_whisper_pack(&packs_dir)).await {
                store.whisper_status.set(Some(status));
            }
        });
    }

    ui_surface()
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
                            text("Offline Whisper Speech-to-Text (whisper.cpp)")
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().card_foreground),
                        )
                        .child(
                            text("Generate private 100% offline WebVTT subtitles & transcripts on demand while keeping the core MSI installer under 30 MB.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(ui_button(
                            "Scan Whisper Pack",
                            ButtonVariant::Primary,
                            ControlSize::Xs,
                            move || {
                                store.refresh_whisper_status();
                                store.show_transient_toast(
                                    "Scanned packs folder and PATH for whisper-cli and GGML models.",
                                    std::time::Duration::from_secs(3),
                                );
                            },
                        ))
                        .child(ui_button(
                            "Open Packs Folder",
                            ButtonVariant::Secondary,
                            ControlSize::Xs,
                            move || {
                                let packs_dir = store.packs_dir.with(|d| d.clone());
                                let _ =
                                    std::fs::create_dir_all(packs_dir.join("offline-transcription"));
                                let _ = open_folder_in_shell(&packs_dir);
                            },
                        )),
                ),
        )
        // Detection status for whisper-cli + installed GGML models
        .child(dynamic(move || {
            let status = store.whisper_status.get();
            let cli_path = status.as_ref().and_then(|s| s.cli_path.clone());
            let installed_models = status
                .as_ref()
                .map(|s| s.installed_models.clone())
                .unwrap_or_default();
            let packs_root = status
                .as_ref()
                .map(|s| s.packs_dir.clone())
                .unwrap_or_else(|| store.packs_dir.with(|d| d.clone()));
            let target_dir = packs_root.join("offline-transcription");

            let (cli_label, cli_tone) = if cli_path.is_some() {
                ("whisper-cli: Detected", BadgeTone::Success)
            } else {
                ("whisper-cli: Not Installed", BadgeTone::Neutral)
            };

            let mut models_row = view().flex_row().flex_wrap().items_center().gap_1();
            if installed_models.is_empty() {
                models_row = models_row.child(
                    text(format!(
                        "No local GGML models found yet. Drop whisper-cli and ggml-*.bin into {}",
                        target_dir.display()
                    ))
                    .selectable(true)
                    .text_xs()
                    .text_color(move || theme().muted_foreground),
                );
            } else {
                for (tier, path) in installed_models {
                    let fname = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| tier.model_filename().to_owned());
                    models_row = models_row.child(ui_badge(
                        SharedString::from(format!("{} ({fname})", tier.display_name())),
                        BadgeTone::Success,
                    ));
                }
            }

            view()
                .p_3()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().background)
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(ui_badge(cli_label, cli_tone))
                        .child(cli_path.map(|p| {
                            text(format!("Binary: {}", p.display()))
                                .selectable(true)
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                        })),
                )
                .child(models_row)
        }))
        .child(ui_separator())
        // Whisper GGML Model Tier Selector Pills
        .child(
            view()
                .gap_2()
                .child(
                    text("Whisper GGML Model Tier")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().card_foreground),
                )
                .child(view().flex_row().flex_wrap().gap_1().children(
                    WhisperModelTier::ALL.into_iter().map(move |tier| {
                        ui_pill_toggle(
                            whisper_tier_pill_label(tier),
                            move || {
                                if store.whisper_model_tier.get() == tier {
                                    PillState::Selected
                                } else {
                                    PillState::Inactive
                                }
                            },
                            move || store.whisper_model_tier.set(tier),
                        )
                    }),
                ))
                // Selected model expected filename + official HuggingFace download URL
                .child(dynamic(move || {
                    let tier = store.whisper_model_tier.get();
                    let installed = store
                        .whisper_status
                        .get()
                        .and_then(|s| s.model_path(tier).map(|p| p.to_path_buf()));
                    let filename = tier.model_filename();
                    let url = tier.download_url();
                    let size_mb = tier.approx_size_mb();
                    let status_badge = if installed.is_some() {
                        ui_badge("Model Installed", BadgeTone::Success)
                    } else {
                        ui_badge("Download On Demand", BadgeTone::Neutral)
                    };

                    view()
                        .p_3()
                        .gap_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().background)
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
                                            text(tier.display_name())
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(ui_badge(
                                            SharedString::from(filename),
                                            BadgeTone::Neutral,
                                        ))
                                        .child(ui_badge(
                                            SharedString::from(format!("~{size_mb} MB")),
                                            BadgeTone::Neutral,
                                        )),
                                )
                                .child(status_badge),
                        )
                        .child(installed.map(|path| {
                            text(format!("Installed path: {}", path.display()))
                                .selectable(true)
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                        }))
                        .child(
                            view()
                                .gap_1()
                                .child(
                                    text("Official HuggingFace GGML Download URL:")
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    text(url)
                                        .selectable(true)
                                        .text_xs()
                                        .text_color(move || theme().foreground),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(ui_button(
                                    "Copy Model URL",
                                    ButtonVariant::Secondary,
                                    ControlSize::Xs,
                                    move || {
                                        drop(set_clipboard_text(url.to_owned()));
                                        store.show_transient_toast(
                                            format!("Copied {filename} download URL to clipboard."),
                                            std::time::Duration::from_secs(3),
                                        );
                                    },
                                ))
                                .child(ui_button(
                                    "Download Model in Browser",
                                    ButtonVariant::Outline,
                                    ControlSize::Xs,
                                    move || {
                                        if let Err(err) = open_url_in_browser(url) {
                                            store.show_transient_toast(
                                                format!("Could not open download URL: {err}"),
                                                std::time::Duration::from_secs(4),
                                            );
                                        }
                                    },
                                )),
                        )
                })),
        )
}
