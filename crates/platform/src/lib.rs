//! Cross-platform OS media controls (`souvlaki`), live OS-wide v4 app icon synchronization,
//! single-instance desktop coordination, sleep inhibition, deep-link routing, pure-Rust QR SVG
//! generation, and desktop shell / clipboard utilities.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod app_icon_sync;
pub mod deep_link;
pub mod fonts;
pub mod media_controls;
pub mod power;
pub mod qr;
pub mod shell;
pub mod single_instance;

use thiserror::Error;

pub use app_icon_sync::{
    APP_DISPLAY_NAME, APP_USER_MODEL_ID, INNO_APP_ID, INSTALLED_ICO_FILENAME, MSI_UPGRADE_CODE,
    active_icon, apply_current_window_icons, apply_icon_os_wide, apply_process_window_icons,
    distinct_user_icon_filename, format_icon_resource_location, set_active_icon_quiet,
};
pub use deep_link::{
    DEEP_LINK_SCHEME, DeepLinkTarget, format_protocol_open_command,
    is_url_protocol_registered_current_user, parse_deep_link, register_url_protocol_current_user,
    unregister_url_protocol_current_user,
};
pub use fonts::list_installed_system_fonts;
pub use media_controls::{
    OsMediaCommand, OsMediaController, OsMediaMetadata, OsMediaPlayback, map_souvlaki_event,
    to_souvlaki_metadata,
};
pub use power::{SleepInhibitKind, SleepInhibitor};
pub use qr::{QrEccLevel, QrMatrix, encode_qr_matrix, encode_qr_svg, encode_qr_svg_data_uri};
pub use shell::{
    build_cf_dib_bytes, copy_image_to_clipboard, open_folder_in_shell, open_url_in_browser,
    validate_browser_url,
};
pub use single_instance::{
    IncomingInstanceMessage, SingleInstanceConfig, SingleInstanceGuard, SingleInstanceRole,
    acquire_or_forward, focus_current_process_windows,
};

/// Error returned by platform integration helpers.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PlatformError {
    /// Deep-link or media URL could not be mapped to a recognized Ecclesia Tube route.
    #[error("unrecognized media link: {0}")]
    UnrecognizedLink(String),
    /// OS media control session could not be initialized or updated.
    #[error("os media controls unavailable: {0}")]
    MediaControlsUnavailable(String),
    /// Single-instance mutex or IPC transport failed.
    #[error("single-instance coordination failed: {0}")]
    SingleInstance(String),
    /// Operating system power inhibition call failed.
    #[error("sleep inhibition error: {0}")]
    PowerInhibit(String),
    /// Operating system URL protocol registration failed.
    #[error("protocol registration failed: {0}")]
    ProtocolRegistration(String),
    /// QR code payload could not be encoded.
    #[error("qr code encoding failed: {0}")]
    QrEncode(String),
    /// OS clipboard operation failed.
    #[error("clipboard operation failed: {0}")]
    Clipboard(String),
    /// Launching a URL or opening a folder in the OS shell failed.
    #[error("desktop shell open failed: {0}")]
    ShellOpen(String),
}
