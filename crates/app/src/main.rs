//! Ecclesia Tube desktop binary powered by Native Shell (NSH) 0.11 + pure-native `libmpv` Direct2D.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::Builder::from_default_env()
        .format_timestamp_millis()
        .init();

    let mut force_new_window = false;
    for arg in std::env::args().skip(1) {
        if arg == "--new-window" {
            force_new_window = true;
        } else if !arg.starts_with('-') {
            ecclesia_tube_app::set_startup_deep_link(arg);
        }
    }

    #[cfg(not(target_os = "windows"))]
    let _ = force_new_window;

    platform::set_ui_sets(vec![nsh_base::registry(), ecclesia_tube_app::registry()]);

    #[cfg(target_os = "windows")]
    let components = {
        let components = platform::Components::default();
        ecclesia_tube_app::register_native_components(&components);
        components
    };

    platform::run_app(
        platform::AppSource::Rust(ecclesia_tube_app::root()),
        platform::AppOptions {
            title: "Ecclesia Tube".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: ecclesia_tube_app::APP_ID.to_owned(),
            size: (1340, 840),
            #[cfg(target_os = "windows")]
            components,
            #[cfg(target_os = "windows")]
            schemes: vec!["ecclesiatube".to_owned()],
            #[cfg(target_os = "windows")]
            single_instance: !force_new_window,
            #[cfg(target_os = "windows")]
            notifications: true,
            ..Default::default()
        },
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("The Ecclesia Tube desktop binary targets Windows, macOS, and Linux.");
