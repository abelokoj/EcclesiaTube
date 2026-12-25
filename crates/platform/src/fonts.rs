//! Cross-platform installed system font family enumeration.
//!
//! - **Windows:** Native Win32 GDI `EnumFontFamiliesExW` (`user32` + `gdi32`, ~2 ms, zero extra
//!   crate dependencies, covers both system fonts and per-user installed fonts).
//! - **Linux / BSD:** Queries Fontconfig (`fc-list : family`) with fallback common families.
//! - **macOS:** Queries `atsutil fonts -list` / standard font directories with common fallbacks.

use std::collections::BTreeMap;

/// Enumerates all installed OS font families deduplicated case-insensitively and sorted
/// alphabetically (vertical `@...` CJK GDI aliases excluded).
#[must_use]
pub fn list_installed_system_fonts() -> Vec<String> {
    #[cfg(target_os = "windows")]
    let raw = win::enumerate_system_fonts();

    #[cfg(target_os = "macos")]
    let raw = macos::enumerate_system_fonts();

    #[cfg(all(unix, not(target_os = "macos")))]
    let raw = unix::enumerate_system_fonts();

    #[cfg(not(any(target_os = "windows", unix)))]
    let raw: Vec<String> = Vec::new();

    normalize_font_list(raw)
}

fn normalize_font_list(raw: Vec<String>) -> Vec<String> {
    let mut dedup: BTreeMap<String, String> = BTreeMap::new();
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() || trimmed.starts_with('@') || trimmed.starts_with('.') {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        dedup.entry(key).or_insert_with(|| trimmed.to_owned());
    }
    if dedup.is_empty() {
        for fallback in fallback_font_families() {
            dedup.insert(fallback.to_ascii_lowercase(), (*fallback).to_owned());
        }
    }
    dedup.into_values().collect()
}

const fn fallback_font_families() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &[
            "Arial",
            "Bahnschrift",
            "Calibri",
            "Cambria",
            "Candara",
            "Cascadia Code",
            "Cascadia Mono",
            "Consolas",
            "Constantia",
            "Corbel",
            "Georgia",
            "Segoe UI",
            "Segoe UI Variable",
            "Tahoma",
            "Times New Roman",
            "Trebuchet MS",
            "Verdana",
        ]
    }
    #[cfg(target_os = "macos")]
    {
        &[
            "Avenir Next",
            "Georgia",
            "Helvetica Neue",
            "Menlo",
            "Optima",
            "SF Mono",
            "SF Pro",
            "Times New Roman",
            "Verdana",
        ]
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        &[
            "Cantarell",
            "DejaVu Sans",
            "DejaVu Serif",
            "Inter",
            "Liberation Sans",
            "Noto Sans",
            "Roboto",
            "Ubuntu",
        ]
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    type Hwnd = *mut c_void;
    type Hdc = *mut c_void;

    const DEFAULT_CHARSET: u8 = 1;
    const LF_FACESIZE: usize = 32;

    #[repr(C)]
    struct LogFontW {
        lf_height: i32,
        lf_width: i32,
        lf_escapement: i32,
        lf_orientation: i32,
        lf_weight: i32,
        lf_italic: u8,
        lf_underline: u8,
        lf_strike_out: u8,
        lf_char_set: u8,
        lf_out_precision: u8,
        lf_clip_precision: u8,
        lf_quality: u8,
        lf_pitch_and_family: u8,
        lf_face_name: [u16; LF_FACESIZE],
    }

    type EnumFontFamExProcW =
        unsafe extern "system" fn(*const LogFontW, *const c_void, u32, isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(hwnd: Hwnd) -> Hdc;
        fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn EnumFontFamiliesExW(
            hdc: Hdc,
            lp_logfont: *const LogFontW,
            lp_proc: EnumFontFamExProcW,
            lparam: isize,
            flags: u32,
        ) -> i32;
    }

    unsafe extern "system" fn collect_family_cb(
        lpelfe: *const LogFontW,
        _lpntme: *const c_void,
        _font_type: u32,
        lparam: isize,
    ) -> i32 {
        if lpelfe.is_null() || lparam == 0 {
            return 1;
        }
        // SAFETY: `EnumFontFamiliesExW` guarantees `lpelfe` points to a valid `ENUMLOGFONTEXW`
        // whose first field is `LOGFONTW`, and `lparam` is the `&mut Vec<String>` passed below
        // on the same thread for the duration of the synchronous enumeration call.
        let face = unsafe { &(*lpelfe).lf_face_name };
        let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
        let name = String::from_utf16_lossy(&face[..len]);
        let trimmed = name.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('@') {
            // SAFETY: `lparam` points to the live `Vec<String>` on the caller stack.
            let out = unsafe { &mut *(lparam as *mut Vec<String>) };
            out.push(trimmed.to_owned());
        }
        1
    }

    pub(super) fn enumerate_system_fonts() -> Vec<String> {
        let mut collected = Vec::with_capacity(256);
        let lf = LogFontW {
            lf_height: 0,
            lf_width: 0,
            lf_escapement: 0,
            lf_orientation: 0,
            lf_weight: 0,
            lf_italic: 0,
            lf_underline: 0,
            lf_strike_out: 0,
            lf_char_set: DEFAULT_CHARSET,
            lf_out_precision: 0,
            lf_clip_precision: 0,
            lf_quality: 0,
            lf_pitch_and_family: 0,
            lf_face_name: [0u16; LF_FACESIZE],
        };
        // SAFETY: `GetDC(null)` acquires the screen DC; `EnumFontFamiliesExW` invokes
        // `collect_family_cb` synchronously on this thread; `ReleaseDC` releases the DC.
        unsafe {
            let hdc = GetDC(null_mut());
            if !hdc.is_null() {
                let lparam = (&raw mut collected) as isize;
                let _ = EnumFontFamiliesExW(hdc, &lf, collect_family_cb, lparam, 0);
                let _ = ReleaseDC(null_mut(), hdc);
            }
        }
        collected
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod unix {
    use std::process::Command;

    pub(super) fn enumerate_system_fonts() -> Vec<String> {
        let Ok(output) = Command::new("fc-list").args([":", "family"]).output() else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut out = Vec::new();
        for line in stdout.lines() {
            for part in line.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_owned());
                }
            }
        }
        out
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::process::Command;

    pub(super) fn enumerate_system_fonts() -> Vec<String> {
        let Ok(output) = Command::new("atsutil").args(["fonts", "-list"]).output() else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut in_families = false;
        let mut out = Vec::new();
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("System Families:") {
                in_families = true;
                continue;
            }
            if trimmed.eq_ignore_ascii_case("System Fonts:") {
                break;
            }
            if in_families && !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_system_fonts_are_deduplicated_and_sorted() {
        let fonts = list_installed_system_fonts();
        assert!(!fonts.is_empty());
        assert!(fonts.iter().all(|f| !f.is_empty() && !f.starts_with('@')));
        let norm = normalize_font_list(vec![
            "Roboto".to_owned(),
            "@Yu Gothic".to_owned(),
            "arial".to_owned(),
            "Arial".to_owned(),
            "  Inter  ".to_owned(),
            ".SF NS".to_owned(),
        ]);
        assert_eq!(norm, vec!["arial", "Inter", "Roboto"]);
    }
}
