//! Workspace-level NSH 0.11 headless UI and design-foundation integration tests for
//! `ecclesia-tube-app` (Studio Light/Cinema Dark tokens, 6 v4 icons, EN/AR RTL, shell flows,
//! true edge-to-edge Fullscreen mode, Sticky Mini-Player scroll hygiene, and Left/Right panel icons).

use std::collections::HashSet;

use ecclesia_tube_app::app_icon::{ico_bytes, preview_data_uri, preview_png_bytes};
use ecclesia_tube_app::ui::i18n::{UiLocale, is_rtl, layout_direction, tr, tr_with};
use ecclesia_tube_app::ui::icons::{IconId, IconTone, cached_svg_uri, clamp_icon_size};
use ecclesia_tube_app::ui::theme::{palette_for_family, sponsor_color_for, theme_definition};
use ecclesia_tube_core::{AppIconStyle, ICON_VARIANT_COUNT, SponsorCategory, ThemeFamily};
use nsh_core::prelude::{LayoutDirection, Points, Size};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn headless_desktop_app_root_mounts_and_navigates_shell_flows() -> Result<(), String> {
    let config = EngineConfig {
        viewport: Size::new(Points(1280.0), Points(800.0)),
        ..EngineConfig::new(ecclesia_tube_app::test_root())
    };
    let mut app = Headless::start(config).map_err(|err| err.to_string())?;

    // Offline deterministic test_root mounts with seeded local channels and omnibar.
    app.wait_for("Subscriptions")?;
    assert!(app.shows("Open Systems Lab"));
    assert!(app.shows("Ctrl+K"));

    // Open Command Palette via omnibar trigger and navigate to Ephemeral Watch Queue.
    app.press("Ctrl+K")?;
    app.wait_for("Go to Subscriptions")?;
    app.press("Go to Ephemeral Watch Queue")?;
    app.wait_for("Promote to Playlist")?;
    assert!(app.shows("Your session Watch Queue is empty"));

    // Return to Subscriptions and open a video on the Watch stage with Enhancement Bar.
    app.press("label:Subscriptions")?;
    app.wait_for("label:Zero-Airspace DirectComposition Video Pipelines in Pure Rust")?;
    app.press("label:Zero-Airspace DirectComposition Video Pipelines in Pure Rust")?;
    app.wait_for("Chapters")?;
    assert!(app.shows("In this video"));
    assert!(app.shows("Transcript"));
    if app.shows("Tools (9)") {
        app.press("label:Toggle enhancement tools drawer")?;
    }
    app.wait_for("label:Capture Screenshot")?;
    app.wait_for("label:Fullscreen (F)")?;
    // Sticky Mini-Player MUST stay hidden at scroll offset 0 while viewing the main Watch stage.
    assert!(!app.shows("Return to Watch video stage"));

    // Enter true edge-to-edge Fullscreen mode and confirm sidebar shell hides + Exit button renders.
    app.press("label:Fullscreen (F)")?;
    app.wait_for("Exit Fullscreen (Esc / F)")?;
    assert!(!app.shows("Subscriptions"));
    assert!(!app.shows("Return to Watch video stage"));

    // Exit Fullscreen cleanly back to the full desktop shell.
    app.press("Exit Fullscreen (Esc / F)")?;
    app.wait_for("Subscriptions")?;
    Ok(())
}

#[test]
fn app_ui_foundation_covers_six_v4_icons_seven_themes_and_bilingual_rtl() {
    assert_eq!(ecclesia_tube_app::APP_ID, "com.ecclesiasoft.ecclesiatube");

    // All 6 packaged v4 application icons have valid PNG previews and 11-frame Windows ICOs.
    let mut uris = HashSet::new();
    for style in AppIconStyle::ALL {
        let png = preview_png_bytes(style);
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let ico = ico_bytes(style);
        assert!(ico.len() > 6 && ico[0] == 0 && ico[1] == 0 && ico[2] == 1 && ico[3] == 0);
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]), 11);
        let uri = preview_data_uri(style);
        assert!(uri.starts_with("data:image/png;base64,"));
        assert!(uris.insert(uri));
    }
    assert_eq!(uris.len(), ICON_VARIANT_COUNT);

    // All 9 OKLCH theme families resolve pure-black video stage, 8 luminous tones, and SponsorBlock colors.
    let families = [
        ThemeFamily::StudioLight,
        ThemeFamily::CinemaDark,
        ThemeFamily::QuietLight,
        ThemeFamily::QuietDark,
        ThemeFamily::OledBlack,
        ThemeFamily::WarmPaper,
        ThemeFamily::MidnightSlate,
        ThemeFamily::HighContrastLight,
        ThemeFamily::HighContrastDark,
    ];
    let tones = [
        IconTone::Blue,
        IconTone::Coral,
        IconTone::Emerald,
        IconTone::Violet,
        IconTone::Amber,
        IconTone::Teal,
        IconTone::Rose,
        IconTone::Indigo,
    ];
    for family in families {
        let def = theme_definition(family).expect("embedded theme TOML parses");
        assert_eq!(
            def.tokens.get("video-stage").map(String::as_str),
            Some("#000000")
        );
        assert_eq!(
            def.tokens.get("hud-foreground").map(String::as_str),
            Some("#ffffff")
        );
        let pal = palette_for_family(family);
        for tone in tones {
            let hex = pal.luminous_hex(tone);
            assert!(hex.starts_with('#') && hex.len() == 7);
        }
        for category in SponsorCategory::ALL {
            let color = sponsor_color_for(family, category);
            assert!(color.a > 0.0);
        }
    }

    // Pure-vector SVG icon bounds, Left/Right panel toggle icons, and bilingual EN/AR RTL flipping.
    assert!((clamp_icon_size(10) - 14.0).abs() < f32::EPSILON);
    assert!((clamp_icon_size(48) - 36.0).abs() < f32::EPSILON);
    assert!(cached_svg_uri(IconId::Shield, "#10b981").starts_with("data:image/svg+xml;base64,"));
    assert!(cached_svg_uri(IconId::Sidebar, "#2563eb").starts_with("data:image/svg+xml;base64,"));
    assert!(
        cached_svg_uri(IconId::PanelRight, "#2563eb").starts_with("data:image/svg+xml;base64,")
    );

    assert_eq!(layout_direction(UiLocale::English), LayoutDirection::Ltr);
    assert_eq!(layout_direction(UiLocale::Arabic), LayoutDirection::Rtl);
    assert!(!is_rtl(UiLocale::English));
    assert!(is_rtl(UiLocale::Arabic));
    assert_eq!(
        tr(UiLocale::English, "nav.subscriptions").as_ref(),
        "Subscriptions"
    );
    assert_eq!(
        tr(UiLocale::Arabic, "nav.subscriptions").as_ref(),
        "الاشتراكات"
    );
    let count_label = tr_with(UiLocale::English, "tabs.tab_list_title", &[("count", "3")]);
    assert_eq!(count_label.as_ref(), "Open tabs (3)");
}
