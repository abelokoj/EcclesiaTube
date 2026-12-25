//! Deep-link URL parser (`ecclesiatube://`, watch, short links, Shorts, Live, channels,
//! `@handle` routes, playlists, search queries, local media files, and external media URLs) plus
//! Windows user-scope URL protocol helpers.

use std::path::{Path, PathBuf};

use ecclesia_tube_core::{
    ChannelId, MediaPlatformKind, PlaylistId, VideoId, classify_media_extension,
};

use crate::PlatformError;

/// Custom URI scheme registered by Ecclesia Tube desktop installers.
pub const DEEP_LINK_SCHEME: &str = "ecclesiatube";

/// Parsed navigation destination produced from a CLI URL or OS protocol invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLinkTarget {
    /// Open a video on the Watch stage with an optional start offset in seconds.
    Watch {
        /// Target video identifier.
        video_id: VideoId,
        /// Optional start timestamp in seconds.
        start_secs: Option<u64>,
    },
    /// Open a channel page by canonical channel ID (`UC...`).
    Channel(ChannelId),
    /// Open a channel page by `@handle` (always stored with a leading `@`).
    ChannelHandle(String),
    /// Open a playlist view.
    Playlist(PlaylistId),
    /// Execute a search query.
    Search(String),
    /// Open a local video, music, audio, or playlist file directly from disk.
    LocalFile(PathBuf),
    /// Open a non-YouTube external HTTP/HTTPS media URL (PeerTube, Odysee, Vimeo, Dailymotion,
    /// Internet Archive, Podcast RSS, direct stream, Twitch, or Rumble).
    ExternalMediaUrl(String),
}

/// Parses an `ecclesiatube://`, YouTube, external media platform URL, or local media file path
/// into a [`DeepLinkTarget`].
///
/// # Errors
/// Returns [`PlatformError::UnrecognizedLink`] if the input does not match a supported link format.
pub fn parse_deep_link(raw: &str) -> Result<DeepLinkTarget, PlatformError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PlatformError::UnrecognizedLink(String::new()));
    }

    let stripped = strip_custom_scheme(trimmed);

    // Handle direct `ecclesiatube://` short forms (`watch/<id>`, `video/<id>`, `channel/<id>`,
    // `@handle`, `playlist/<id>`, `search?q=...`, `search/<query>`).
    if stripped.len() != trimmed.len()
        && !is_http_or_https(stripped)
        && strip_prefix_ignore_ascii_case(stripped, "file://").is_none()
        && let Some(target) = parse_scheme_relative(stripped)
    {
        return Ok(target);
    }

    // Handle `file:///...` URIs, Windows drive/UNC paths, and POSIX absolute media paths.
    if let Some(local_path) = parse_local_file_target(stripped) {
        return Ok(DeepLinkTarget::LocalFile(local_path));
    }

    // Detect non-YouTube external media URLs before YouTube path heuristics (so `/@handle` on
    // Odysee or `/embed/` on Vimeo/Rumble routes as an external media URL instead of YouTube).
    if is_http_or_https(stripped)
        && let Some(platform) = MediaPlatformKind::detect_from_input(stripped)
        && is_external_http_platform(platform)
    {
        return Ok(DeepLinkTarget::ExternalMediaUrl(stripped.to_owned()));
    }

    // Handle `youtu.be/<id>` short links.
    if let Some(rest) = strip_http_host_prefix(stripped, "youtu.be/") {
        let (id_part, query) = split_query(rest);
        let id_clean = id_part.trim_end_matches('/');
        if let Ok(video_id) = VideoId::try_new(id_clean) {
            return Ok(DeepLinkTarget::Watch {
                video_id,
                start_secs: parse_timestamp_query(query),
            });
        }
    }

    // Handle standard watch URLs (`.../watch?v=<id>`).
    if let Some((_, query)) = stripped.split_once("/watch?") {
        let query = strip_fragment(query);
        let mut video_id: Option<VideoId> = None;
        let mut start_secs: Option<u64> = None;
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("v=") {
                video_id = VideoId::try_new(val).ok();
            } else if let Some(val) = pair.strip_prefix("t=") {
                start_secs = parse_duration_seconds(val);
            }
        }
        if let Some(video_id) = video_id {
            return Ok(DeepLinkTarget::Watch {
                video_id,
                start_secs,
            });
        }
    }

    // Handle `/shorts/<id>`, `/live/<id>`, and `/embed/<id>`.
    for marker in ["/shorts/", "/live/", "/embed/"] {
        if let Some((_, rest)) = stripped.split_once(marker) {
            let (id_part, query) = split_query(rest);
            let id_clean = id_part.split('/').next().unwrap_or("");
            if let Ok(video_id) = VideoId::try_new(id_clean) {
                return Ok(DeepLinkTarget::Watch {
                    video_id,
                    start_secs: parse_timestamp_query(query),
                });
            }
        }
    }

    // Handle `/channel/<id>`.
    if let Some((_, rest)) = stripped.split_once("/channel/") {
        let id_clean = rest.split(['/', '?', '#']).next().unwrap_or("");
        if let Ok(channel_id) = ChannelId::try_new(id_clean) {
            return Ok(DeepLinkTarget::Channel(channel_id));
        }
    }

    // Handle `/@handle` channel routes (`https://www.youtube.com/@handle[/videos]`).
    if let Some((_, rest)) = stripped.split_once("/@") {
        let handle_raw = rest.split(['/', '?', '#']).next().unwrap_or("");
        if let Some(normalized) = normalize_handle(handle_raw) {
            return Ok(DeepLinkTarget::ChannelHandle(normalized));
        }
    }

    // Handle `/playlist?list=<id>`.
    if let Some((_, query)) = stripped.split_once("/playlist?") {
        let query = strip_fragment(query);
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("list=")
                && let Ok(playlist_id) = PlaylistId::try_new(val)
            {
                return Ok(DeepLinkTarget::Playlist(playlist_id));
            }
        }
    }

    // Handle `/results?search_query=<query>`.
    if let Some((_, query)) = stripped.split_once("/results?") {
        let query = strip_fragment(query);
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("search_query=") {
                let decoded = percent_decode_query(val);
                let cleaned = decoded.trim();
                if !cleaned.is_empty() {
                    return Ok(DeepLinkTarget::Search(cleaned.to_owned()));
                }
            }
        }
    }

    Err(PlatformError::UnrecognizedLink(trimmed.to_owned()))
}

fn is_http_or_https(raw: &str) -> bool {
    strip_prefix_ignore_ascii_case(raw, "https://").is_some()
        || strip_prefix_ignore_ascii_case(raw, "http://").is_some()
}

const fn is_external_http_platform(platform: MediaPlatformKind) -> bool {
    matches!(
        platform,
        MediaPlatformKind::PeerTube
            | MediaPlatformKind::Odysee
            | MediaPlatformKind::Vimeo
            | MediaPlatformKind::Dailymotion
            | MediaPlatformKind::InternetArchive
            | MediaPlatformKind::PodcastRss
            | MediaPlatformKind::DirectStream
            | MediaPlatformKind::Twitch
            | MediaPlatformKind::Rumble
    )
}

fn parse_local_file_target(raw: &str) -> Option<PathBuf> {
    let unquoted = strip_matching_quotes(raw.trim());
    if unquoted.is_empty() {
        return None;
    }

    let candidate = if let Some(rest) = strip_prefix_ignore_ascii_case(unquoted, "file://") {
        let rest_no_host = strip_prefix_ignore_ascii_case(rest, "localhost")
            .filter(|after| after.starts_with('/'))
            .unwrap_or(rest);
        let decoded = percent_decode_path(rest_no_host);
        normalize_file_uri_path(&decoded)
    } else if is_windows_drive_path(unquoted)
        || unquoted.starts_with(r"\\")
        || (unquoted.starts_with('/') && !unquoted.starts_with("//"))
    {
        PathBuf::from(unquoted)
    } else {
        return None;
    };

    if has_recognized_media_extension(&candidate) || candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

fn has_recognized_media_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .and_then(classify_media_extension)
        .is_some()
}

fn is_windows_drive_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn normalize_file_uri_path(decoded: &str) -> PathBuf {
    let bytes = decoded.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes[3] == b'/' || bytes[3] == b'\\')
    {
        PathBuf::from(&decoded[1..])
    } else {
        PathBuf::from(decoded)
    }
}

fn strip_matching_quotes(raw: &str) -> &str {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
}

fn strip_prefix_ignore_ascii_case<'a>(raw: &'a str, prefix: &str) -> Option<&'a str> {
    if raw.len() >= prefix.len()
        && raw.is_char_boundary(prefix.len())
        && raw[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&raw[prefix.len()..])
    } else {
        None
    }
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                from_hex_nibble(bytes[idx + 1]),
                from_hex_nibble(bytes[idx + 2]),
            )
        {
            out.push((hi << 4) | lo);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_custom_scheme(raw: &str) -> &str {
    if raw.len() >= DEEP_LINK_SCHEME.len() + 3
        && raw[..DEEP_LINK_SCHEME.len()].eq_ignore_ascii_case(DEEP_LINK_SCHEME)
        && raw[DEEP_LINK_SCHEME.len()..].starts_with("://")
    {
        return &raw[DEEP_LINK_SCHEME.len() + 3..];
    }
    if raw.len() > DEEP_LINK_SCHEME.len()
        && raw[..DEEP_LINK_SCHEME.len()].eq_ignore_ascii_case(DEEP_LINK_SCHEME)
        && raw[DEEP_LINK_SCHEME.len()..].starts_with(':')
    {
        return &raw[DEEP_LINK_SCHEME.len() + 1..];
    }
    raw
}

fn strip_http_host_prefix<'a>(raw: &'a str, host_with_slash: &str) -> Option<&'a str> {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    if rest.len() >= host_with_slash.len()
        && rest[..host_with_slash.len()].eq_ignore_ascii_case(host_with_slash)
    {
        Some(&rest[host_with_slash.len()..])
    } else {
        None
    }
}

fn parse_scheme_relative(stripped: &str) -> Option<DeepLinkTarget> {
    let clean = stripped.trim_start_matches('/');
    if let Some(handle_part) = clean.strip_prefix('@') {
        let raw_handle = handle_part.split(['/', '?', '#']).next().unwrap_or("");
        return normalize_handle(raw_handle).map(DeepLinkTarget::ChannelHandle);
    }

    let (path, query) = split_query(clean);
    let trimmed_path = path.trim_end_matches('/');

    if trimmed_path.eq_ignore_ascii_case("watch") {
        let mut video_id = None;
        let mut start_secs = None;
        for pair in query.split('&') {
            if let Some(v) = pair.strip_prefix("v=") {
                video_id = VideoId::try_new(v).ok();
            } else if let Some(t) = pair.strip_prefix("t=") {
                start_secs = parse_duration_seconds(t);
            }
        }
        if let Some(video_id) = video_id {
            return Some(DeepLinkTarget::Watch {
                video_id,
                start_secs,
            });
        }
    }

    if let Some(id_raw) = trimmed_path
        .strip_prefix("watch/")
        .or_else(|| trimmed_path.strip_prefix("video/"))
        .or_else(|| trimmed_path.strip_prefix("shorts/"))
        .or_else(|| trimmed_path.strip_prefix("live/"))
    {
        let id = id_raw.split('/').next().unwrap_or("");
        if let Ok(video_id) = VideoId::try_new(id) {
            return Some(DeepLinkTarget::Watch {
                video_id,
                start_secs: parse_timestamp_query(query),
            });
        }
    }

    if let Some(id_raw) = trimmed_path.strip_prefix("channel/") {
        let id = id_raw.split('/').next().unwrap_or("");
        if let Ok(channel_id) = ChannelId::try_new(id) {
            return Some(DeepLinkTarget::Channel(channel_id));
        }
    }

    if trimmed_path.eq_ignore_ascii_case("playlist") {
        for pair in query.split('&') {
            if let Some(list_id) = pair.strip_prefix("list=")
                && let Ok(playlist_id) = PlaylistId::try_new(list_id)
            {
                return Some(DeepLinkTarget::Playlist(playlist_id));
            }
        }
    }
    if let Some(id_raw) = trimmed_path.strip_prefix("playlist/") {
        let id = id_raw.split('/').next().unwrap_or("");
        if let Ok(playlist_id) = PlaylistId::try_new(id) {
            return Some(DeepLinkTarget::Playlist(playlist_id));
        }
    }

    if trimmed_path.eq_ignore_ascii_case("search") || trimmed_path.eq_ignore_ascii_case("results") {
        for pair in query.split('&') {
            if let Some(val) = pair
                .strip_prefix("q=")
                .or_else(|| pair.strip_prefix("search_query="))
            {
                let decoded = percent_decode_query(val);
                let cleaned = decoded.trim();
                if !cleaned.is_empty() {
                    return Some(DeepLinkTarget::Search(cleaned.to_owned()));
                }
            }
        }
    }
    if let Some(q_raw) = trimmed_path.strip_prefix("search/") {
        let decoded = percent_decode_query(q_raw);
        let cleaned = decoded.trim();
        if !cleaned.is_empty() {
            return Some(DeepLinkTarget::Search(cleaned.to_owned()));
        }
    }

    None
}

fn split_query(raw: &str) -> (&str, &str) {
    let without_frag = strip_fragment(raw);
    without_frag.split_once('?').unwrap_or((without_frag, ""))
}

fn strip_fragment(raw: &str) -> &str {
    raw.split_once('#').map_or(raw, |(head, _)| head)
}

fn normalize_handle(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('@');
    if trimmed.is_empty() || trimmed.len() > 100 {
        return None;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        Some(format!("@{trimmed}"))
    } else {
        None
    }
}

fn parse_timestamp_query(query: &str) -> Option<u64> {
    query.split('&').find_map(|pair| {
        pair.strip_prefix("t=")
            .or_else(|| pair.strip_prefix("start="))
            .and_then(parse_duration_seconds)
    })
}

/// Parses integer seconds (`"42"`, `"42s"`) or composite HMS durations (`"1h2m3s"`, `"2m30s"`).
fn parse_duration_seconds(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(plain) = trimmed.trim_end_matches('s').parse::<u64>() {
        return Some(plain);
    }

    let mut total: u64 = 0;
    let mut current: u64 = 0;
    let mut saw_digit = false;
    let mut saw_unit = false;

    for ch in trimmed.chars() {
        if let Some(digit) = ch.to_digit(10) {
            current = current.checked_mul(10)?.checked_add(u64::from(digit))?;
            saw_digit = true;
        } else {
            if !saw_digit {
                return None;
            }
            let mult = match ch.to_ascii_lowercase() {
                'h' => 3600,
                'm' => 60,
                's' => 1,
                _ => return None,
            };
            total = total.checked_add(current.checked_mul(mult)?)?;
            current = 0;
            saw_digit = false;
            saw_unit = true;
        }
    }

    if saw_digit {
        total = total.checked_add(current)?;
        saw_unit = true;
    }
    saw_unit.then_some(total)
}

fn percent_decode_query(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        match bytes[idx] {
            b'+' => {
                out.push(b' ');
                idx += 1;
            }
            b'%' if idx + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (
                    from_hex_nibble(bytes[idx + 1]),
                    from_hex_nibble(bytes[idx + 2]),
                ) {
                    out.push((hi << 4) | lo);
                    idx += 3;
                } else {
                    out.push(b'%');
                    idx += 1;
                }
            }
            b => {
                out.push(b);
                idx += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn from_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Formats the Windows shell `open\command` string for invoking `exe_path` with a URL argument.
#[must_use]
pub fn format_protocol_open_command(exe_path: &Path) -> String {
    format!("\"{}\" \"%1\"", exe_path.display())
}

/// Registers the `ecclesiatube://` URL protocol handler under `HKCU\Software\Classes\ecclesiatube`
/// on Windows (no administrator elevation required).
///
/// # Errors
/// Returns [`PlatformError::ProtocolRegistration`] on non-Windows hosts or registry failure.
pub fn register_url_protocol_current_user(
    exe_path: &Path,
    icon_location: Option<&str>,
) -> Result<(), PlatformError> {
    #[cfg(target_os = "windows")]
    {
        win_reg::register_protocol(exe_path, icon_location)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (exe_path, icon_location);
        Err(PlatformError::ProtocolRegistration(
            "Windows registry protocol registration is only available on Windows".to_owned(),
        ))
    }
}

/// Removes the user-scope `ecclesiatube://` URL protocol handler under `HKCU\Software\Classes`.
///
/// # Errors
/// Returns [`PlatformError::ProtocolRegistration`] if removal fails.
pub fn unregister_url_protocol_current_user() -> Result<(), PlatformError> {
    #[cfg(target_os = "windows")]
    {
        win_reg::unregister_protocol()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(PlatformError::ProtocolRegistration(
            "Windows registry protocol unregistration is only available on Windows".to_owned(),
        ))
    }
}

/// Returns `true` when `ecclesiatube://` is registered under `HKCU\Software\Classes\ecclesiatube`.
#[must_use]
pub fn is_url_protocol_registered_current_user() -> bool {
    #[cfg(target_os = "windows")]
    {
        win_reg::is_protocol_registered()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
mod win_reg {
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use super::{DEEP_LINK_SCHEME, format_protocol_open_command};
    use crate::PlatformError;

    type Hkey = *mut c_void;

    const HKEY_CURRENT_USER_RAW: usize = (0x8000_0001u32 as i32 as isize) as usize;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const KEY_CREATE_SUB_KEY: u32 = 0x0004;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegCreateKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            sam_desired: u32,
            security_attributes: *const c_void,
            phk_result: *mut Hkey,
            disposition: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut Hkey,
        ) -> i32;
        fn RegSetValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteTreeW(hkey: Hkey, sub_key: *const u16) -> i32;
        fn RegCloseKey(hkey: Hkey) -> i32;
    }

    struct RegKeyGuard(Hkey);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an open registry key handle created or opened by advapi32.
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    fn hkey_current_user() -> Hkey {
        std::ptr::without_provenance_mut(HKEY_CURRENT_USER_RAW)
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn set_sz(subkey: &str, value_name: &str, value: &str) -> Result<(), PlatformError> {
        let subkey_w = wide_nul(subkey);
        let mut raw_key: Hkey = std::ptr::null_mut();
        // SAFETY: `subkey_w` is NUL-terminated UTF-16; `raw_key` receives the opened handle.
        let status = unsafe {
            RegCreateKeyExW(
                hkey_current_user(),
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_SET_VALUE | KEY_CREATE_SUB_KEY,
                std::ptr::null(),
                &raw mut raw_key,
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS || raw_key.is_null() {
            return Err(PlatformError::ProtocolRegistration(format!(
                "RegCreateKeyExW({subkey}) failed with Win32 error {status}"
            )));
        }
        let guard = RegKeyGuard(raw_key);
        let value_w = wide_nul(value);
        let cb_data = u32::try_from(value_w.len().saturating_mul(2))
            .map_err(|err| PlatformError::ProtocolRegistration(err.to_string()))?;
        let name_w = wide_nul(value_name);
        let name_ptr = if value_name.is_empty() {
            std::ptr::null()
        } else {
            name_w.as_ptr()
        };
        // SAFETY: `guard.0` is open with `KEY_SET_VALUE` and `value_w` holds `cb_data` bytes.
        let set_status = unsafe {
            RegSetValueExW(
                guard.0,
                name_ptr,
                0,
                REG_SZ,
                value_w.as_ptr().cast::<u8>(),
                cb_data,
            )
        };
        if set_status != ERROR_SUCCESS {
            return Err(PlatformError::ProtocolRegistration(format!(
                "RegSetValueExW({subkey}\\{value_name}) failed with Win32 error {set_status}"
            )));
        }
        Ok(())
    }

    pub(super) fn register_protocol(
        exe_path: &Path,
        icon_location: Option<&str>,
    ) -> Result<(), PlatformError> {
        let base = format!(r"Software\Classes\{DEEP_LINK_SCHEME}");
        set_sz(&base, "", "URL:Ecclesia Tube Protocol")?;
        set_sz(&base, "URL Protocol", "")?;

        let default_icon = icon_location
            .map(str::to_owned)
            .unwrap_or_else(|| format!("\"{}\",0", exe_path.display()));
        set_sz(&format!(r"{base}\DefaultIcon"), "", &default_icon)?;
        set_sz(
            &format!(r"{base}\shell\open\command"),
            "",
            &format_protocol_open_command(exe_path),
        )?;
        Ok(())
    }

    pub(super) fn unregister_protocol() -> Result<(), PlatformError> {
        let base = format!(r"Software\Classes\{DEEP_LINK_SCHEME}");
        let base_w = wide_nul(&base);
        // SAFETY: Deletes only our own `HKCU\Software\Classes\ecclesiatube` protocol key tree.
        let status = unsafe { RegDeleteTreeW(hkey_current_user(), base_w.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(PlatformError::ProtocolRegistration(format!(
                "RegDeleteTreeW({base}) failed with Win32 error {status}"
            )))
        }
    }

    pub(super) fn is_protocol_registered() -> bool {
        let cmd_key = format!(r"Software\Classes\{DEEP_LINK_SCHEME}\shell\open\command");
        let cmd_w = wide_nul(&cmd_key);
        let mut raw_key: Hkey = std::ptr::null_mut();
        // SAFETY: Read-only existence probe on our own HKCU protocol key.
        let status = unsafe {
            RegOpenKeyExW(
                hkey_current_user(),
                cmd_w.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &raw mut raw_key,
            )
        };
        if status == ERROR_SUCCESS && !raw_key.is_null() {
            let _guard = RegKeyGuard(raw_key);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_short_shorts_live_and_hms_timestamps() {
        let watch = parse_deep_link("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1h2m3s")
            .expect("parse hms watch url");
        assert_eq!(
            watch,
            DeepLinkTarget::Watch {
                video_id: VideoId::try_new("dQw4w9WgXcQ").expect("valid id"),
                start_secs: Some(3723),
            }
        );

        let short = parse_deep_link("ecclesiatube://https://youtu.be/dQw4w9WgXcQ?t=15")
            .expect("parse custom scheme short url");
        assert_eq!(
            short,
            DeepLinkTarget::Watch {
                video_id: VideoId::try_new("dQw4w9WgXcQ").expect("valid id"),
                start_secs: Some(15),
            }
        );

        let shorts = parse_deep_link("https://www.youtube.com/shorts/abcDEF12345")
            .expect("parse shorts url");
        assert_eq!(
            shorts,
            DeepLinkTarget::Watch {
                video_id: VideoId::try_new("abcDEF12345").expect("valid id"),
                start_secs: None,
            }
        );

        let live = parse_deep_link("https://www.youtube.com/live/xyz98765432?t=2m10s")
            .expect("parse live url");
        assert_eq!(
            live,
            DeepLinkTarget::Watch {
                video_id: VideoId::try_new("xyz98765432").expect("valid id"),
                start_secs: Some(130),
            }
        );
    }

    #[test]
    fn parses_channels_handles_playlists_and_search_queries() {
        let ch = parse_deep_link("https://www.youtube.com/channel/UC1234567890/videos")
            .expect("parse channel");
        assert_eq!(
            ch,
            DeepLinkTarget::Channel(ChannelId::try_new("UC1234567890").expect("valid channel"))
        );

        let handle = parse_deep_link("https://www.youtube.com/@RustLang_Official/videos")
            .expect("parse @handle");
        assert_eq!(
            handle,
            DeepLinkTarget::ChannelHandle("@RustLang_Official".to_owned())
        );

        let scheme_handle =
            parse_deep_link("ecclesiatube://@RustLang_Official").expect("parse scheme @handle");
        assert_eq!(
            scheme_handle,
            DeepLinkTarget::ChannelHandle("@RustLang_Official".to_owned())
        );

        let pl = parse_deep_link("https://www.youtube.com/playlist?list=PL_example_123")
            .expect("parse playlist");
        assert_eq!(
            pl,
            DeepLinkTarget::Playlist(
                PlaylistId::try_new("PL_example_123").expect("valid playlist")
            )
        );

        let search =
            parse_deep_link("https://www.youtube.com/results?search_query=rust+graphics+%26+video")
                .expect("parse search results url");
        assert_eq!(
            search,
            DeepLinkTarget::Search("rust graphics & video".to_owned())
        );

        let scheme_search =
            parse_deep_link("ecclesiatube://search?q=audio%20processing").expect("scheme search");
        assert_eq!(
            scheme_search,
            DeepLinkTarget::Search("audio processing".to_owned())
        );
    }

    #[test]
    fn formats_protocol_open_command_cleanly() {
        let exe = Path::new(r"D:\Program Files\Ecclesia Tube\ecclesiatube.exe");
        assert_eq!(
            format_protocol_open_command(exe),
            r#""D:\Program Files\Ecclesia Tube\ecclesiatube.exe" "%1""#
        );
    }

    #[test]
    fn parses_local_media_file_uris_windows_paths_posix_paths_and_existing_files() {
        let win = parse_deep_link(r"D:\Media\Videos\Lecture_01.mkv")
            .expect("parse windows local media path");
        assert_eq!(
            win,
            DeepLinkTarget::LocalFile(PathBuf::from(r"D:\Media\Videos\Lecture_01.mkv"))
        );

        let file_uri_win = parse_deep_link("file:///C:/Music/Track%2001%20C++.flac")
            .expect("parse file:/// windows uri");
        assert_eq!(
            file_uri_win,
            DeepLinkTarget::LocalFile(PathBuf::from("C:/Music/Track 01 C++.flac"))
        );

        let posix = parse_deep_link("/mnt/media/podcasts/episode.opus")
            .expect("parse posix local media path");
        assert_eq!(
            posix,
            DeepLinkTarget::LocalFile(PathBuf::from("/mnt/media/podcasts/episode.opus"))
        );

        let file_uri_posix =
            parse_deep_link("file:///home/user/demo.mp4").expect("parse file:/// posix uri");
        assert_eq!(
            file_uri_posix,
            DeepLinkTarget::LocalFile(PathBuf::from("/home/user/demo.mp4"))
        );

        let temp = tempfile::TempDir::new().expect("tempdir");
        let existing_file = temp.path().join("custom_stream.bin");
        std::fs::write(&existing_file, b"media-bytes").expect("write temp file");
        let existing_target =
            parse_deep_link(&existing_file.to_string_lossy()).expect("parse existing disk file");
        assert_eq!(existing_target, DeepLinkTarget::LocalFile(existing_file));

        assert!(parse_deep_link("/nonexistent/notes.txt").is_err());
    }

    #[test]
    fn parses_external_multi_platform_media_urls() {
        let urls = [
            "https://peertube.example.org/w/abc123XYZ",
            "https://odysee.com/@SystemsChannel:1/zero-copy-video:a",
            "https://vimeo.com/123456789",
            "https://www.dailymotion.com/video/x8abcde",
            "https://archive.org/details/prelinger_sample_1955",
            "https://feeds.example.org/podcast/show.rss",
            "https://cdn.example.org/live/stream.m3u8",
            "https://cdn.example.org/audio/symphony.flac",
            "https://www.twitch.tv/livechannel",
            "https://rumble.com/v123abc-demo.html",
        ];

        for url in urls {
            let parsed = parse_deep_link(url).expect("parse external media url");
            assert_eq!(parsed, DeepLinkTarget::ExternalMediaUrl(url.to_owned()));
        }

        let wrapped = parse_deep_link("ecclesiatube://https://vimeo.com/123456789")
            .expect("parse wrapped external media url");
        assert_eq!(
            wrapped,
            DeepLinkTarget::ExternalMediaUrl("https://vimeo.com/123456789".to_owned())
        );
    }
}
