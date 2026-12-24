//! OS desktop shell integration: native image clipboard (`CF_DIB` on Windows), opening folders
//! in the system file explorer, and launching validated `http(s)://` URLs in the default browser.

use std::path::Path;

use crate::PlatformError;

/// Validates that `url` is a safe `http://` or `https://` web URL containing no control chars.
///
/// # Errors
/// Returns [`PlatformError::ShellOpen`] if the URL is empty, uses an unsafe scheme, or contains
/// control characters.
pub fn validate_browser_url(url: &str) -> Result<&str, PlatformError> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(PlatformError::ShellOpen("URL must not be empty".to_owned()));
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(PlatformError::ShellOpen(
            "URL must not contain control characters".to_owned(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(PlatformError::ShellOpen(
            "only http:// and https:// URLs may be opened in the browser".to_owned(),
        ));
    }
    Ok(trimmed)
}

/// Builds a bottom-up 32-bit `CF_DIB` (`BITMAPINFOHEADER` + BGRA pixels) buffer from tightly
/// packed top-down BGRA frame pixels (`width * height * 4` bytes).
///
/// # Errors
/// Returns [`PlatformError::Clipboard`] if dimensions or buffer length are invalid.
pub fn build_cf_dib_bytes(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>, PlatformError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(bgra.len()) {
        return Err(PlatformError::Clipboard(format!(
            "invalid BGRA image dimensions {width}x{height} for {} bytes",
            bgra.len()
        )));
    }
    let Ok(w_i32) = i32::try_from(width) else {
        return Err(PlatformError::Clipboard(
            "image width exceeds i32".to_owned(),
        ));
    };
    let Ok(h_i32) = i32::try_from(height) else {
        return Err(PlatformError::Clipboard(
            "image height exceeds i32".to_owned(),
        ));
    };
    let Ok(img_bytes_u32) = u32::try_from(bgra.len()) else {
        return Err(PlatformError::Clipboard(
            "image payload exceeds 4 GiB".to_owned(),
        ));
    };

    let row_bytes = (width as usize) * 4;
    let mut dib = Vec::with_capacity(40 + bgra.len());
    // 40-byte BITMAPINFOHEADER (bottom-up 32bpp uncompressed BI_RGB).
    dib.extend_from_slice(&40_u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&w_i32.to_le_bytes()); // biWidth
    dib.extend_from_slice(&h_i32.to_le_bytes()); // biHeight (>0 = bottom-up for universal app paste)
    dib.extend_from_slice(&1_u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32_u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0_u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&img_bytes_u32.to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0_i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0_i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0_u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0_u32.to_le_bytes()); // biClrImportant

    // Copy rows bottom-to-top with opaque alpha (`255`) so all desktop paste targets render cleanly.
    for row in (0..height as usize).rev() {
        let src_row = &bgra[row * row_bytes..(row + 1) * row_bytes];
        let (pixels, _) = src_row.as_chunks::<4>();
        for px in pixels {
            dib.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    Ok(dib)
}

/// Copies a tightly packed top-down BGRA image frame directly onto the OS clipboard (`CF_DIB` on
/// Windows).
///
/// # Errors
/// Returns [`PlatformError::Clipboard`] if image dimensions are invalid or the OS clipboard rejects
/// the write.
pub fn copy_image_to_clipboard(width: u32, height: u32, bgra: &[u8]) -> Result<(), PlatformError> {
    let dib = build_cf_dib_bytes(width, height, bgra)?;
    copy_cf_dib_os(&dib)
}

/// Opens a directory (or reveals a file in its parent folder) in the OS file manager without
/// shell command interpolation.
///
/// # Errors
/// Returns [`PlatformError::ShellOpen`] if `path` is empty or the OS file manager cannot be launched.
pub fn open_folder_in_shell(path: &Path) -> Result<(), PlatformError> {
    if path.as_os_str().is_empty() {
        return Err(PlatformError::ShellOpen(
            "folder path must not be empty".to_owned(),
        ));
    }
    open_folder_os(path)
}

/// Opens a validated `http://` or `https://` URL in the user's default web browser.
///
/// # Errors
/// Returns [`PlatformError::ShellOpen`] if `url` fails validation or the OS launcher fails.
pub fn open_url_in_browser(url: &str) -> Result<(), PlatformError> {
    let safe_url = validate_browser_url(url)?;
    open_url_os(safe_url)
}

#[cfg(target_os = "windows")]
fn copy_cf_dib_os(dib: &[u8]) -> Result<(), PlatformError> {
    use std::ffi::c_void;

    const CF_DIB: u32 = 8;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: Paired with a successful `OpenClipboard` call on this thread.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    // SAFETY: Passing null owner opens the process clipboard cleanly for atomic update.
    if unsafe { OpenClipboard(std::ptr::null_mut()) } == 0 {
        return Err(PlatformError::Clipboard(
            "Win32 OpenClipboard failed (clipboard busy)".to_owned(),
        ));
    }
    let _guard = ClipboardGuard;

    // SAFETY: Clipboard is currently open on this thread.
    if unsafe { EmptyClipboard() } == 0 {
        return Err(PlatformError::Clipboard(
            "Win32 EmptyClipboard failed".to_owned(),
        ));
    }

    // SAFETY: Allocates movable global memory of `dib.len()` bytes required by `SetClipboardData`.
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, dib.len()) };
    if hmem.is_null() {
        return Err(PlatformError::Clipboard(
            "Win32 GlobalAlloc failed for CF_DIB payload".to_owned(),
        ));
    }

    // SAFETY: `hmem` is a valid newly allocated movable handle of size `dib.len()`.
    let locked = unsafe { GlobalLock(hmem) };
    if locked.is_null() {
        // SAFETY: `hmem` has not been transferred to the clipboard; free on failure.
        unsafe {
            let _ = GlobalFree(hmem);
        }
        return Err(PlatformError::Clipboard(
            "Win32 GlobalLock failed".to_owned(),
        ));
    }

    // SAFETY: Both pointers are valid for `dib.len()` non-overlapping bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(dib.as_ptr(), locked.cast::<u8>(), dib.len());
        let _ = GlobalUnlock(hmem);
    }

    // SAFETY: Transfers ownership of `hmem` to the Windows clipboard when non-null is returned.
    let result = unsafe { SetClipboardData(CF_DIB, hmem) };
    if result.is_null() {
        // SAFETY: Ownership was NOT transferred on failure; free `hmem` to avoid leak.
        unsafe {
            let _ = GlobalFree(hmem);
        }
        return Err(PlatformError::Clipboard(
            "Win32 SetClipboardData(CF_DIB) failed".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn copy_cf_dib_os(_dib: &[u8]) -> Result<(), PlatformError> {
    Err(PlatformError::Clipboard(
        "native image clipboard is currently implemented on Windows".to_owned(),
    ))
}

#[cfg(target_os = "windows")]
fn open_folder_os(path: &Path) -> Result<(), PlatformError> {
    let mut cmd = std::process::Command::new("explorer.exe");
    if path.is_file() {
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path.as_os_str());
        cmd.arg(arg);
    } else {
        cmd.arg(path);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|err| PlatformError::ShellOpen(format!("explorer.exe failed: {err}")))
}

#[cfg(target_os = "macos")]
fn open_folder_os(path: &Path) -> Result<(), PlatformError> {
    let mut cmd = std::process::Command::new("open");
    if path.is_file() {
        cmd.arg("-R");
    }
    cmd.arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|err| PlatformError::ShellOpen(format!("open failed: {err}")))
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn open_folder_os(path: &Path) -> Result<(), PlatformError> {
    let target = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    std::process::Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|err| PlatformError::ShellOpen(format!("xdg-open failed: {err}")))
}

#[cfg(target_os = "windows")]
fn open_url_os(url: &str) -> Result<(), PlatformError> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const SW_SHOWNORMAL: i32 = 1;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    let op_wide: Vec<u16> = std::ffi::OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let url_wide: Vec<u16> = std::ffi::OsStr::new(url)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Both wide strings are NUL-terminated and live for the duration of `ShellExecuteW`.
    // Return values > 32 indicate success per Win32 `ShellExecuteW` documentation.
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op_wide.as_ptr(),
            url_wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if rc <= 32 {
        return Err(PlatformError::ShellOpen(format!(
            "ShellExecuteW failed with code {rc}"
        )));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn open_url_os(url: &str) -> Result<(), PlatformError> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|err| PlatformError::ShellOpen(format!("open URL failed: {err}")))
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn open_url_os(url: &str) -> Result<(), PlatformError> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|err| PlatformError::ShellOpen(format!("xdg-open URL failed: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_bottom_up_cf_dib_from_top_down_bgra() {
        // 2x2 top-down BGRA: row 0 = blue, red; row 1 = green, white.
        let bgra = [
            255, 0, 0, 0, 0, 0, 255, 0, // row 0 (top)
            0, 255, 0, 0, 255, 255, 255, 0, // row 1 (bottom)
        ];
        let dib = build_cf_dib_bytes(2, 2, &bgra).expect("build CF_DIB");
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]), 40);
        assert_eq!(i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]), 2);
        assert_eq!(i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]), 2);
        assert_eq!(u16::from_le_bytes([dib[14], dib[15]]), 32);
        // Bottom row appears first in bottom-up DIB, with alpha forced opaque (255).
        assert_eq!(&dib[40..48], &[0, 255, 0, 255, 255, 255, 255, 255]);
        assert_eq!(&dib[48..56], &[255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn validates_browser_urls_and_rejects_unsafe_schemes() {
        assert_eq!(
            validate_browser_url("https://www.youtube.com/watch?v=4X7DhyFcCEM&t=42s")
                .expect("valid https"),
            "https://www.youtube.com/watch?v=4X7DhyFcCEM&t=42s"
        );
        assert!(validate_browser_url("http://example.invalid/watch").is_ok());
        assert!(validate_browser_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_browser_url("javascript:alert(1)").is_err());
        assert!(validate_browser_url("https://example.invalid/a\nb").is_err());
        assert!(validate_browser_url("   ").is_err());
        assert!(open_folder_in_shell(Path::new("")).is_err());
    }
}
