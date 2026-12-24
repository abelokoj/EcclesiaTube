//! Instant OS-wide live v4 application icon synchronization (`RT_GROUP_ICON 1..=6`).
//!
//! Changing the active [`AppIconStyle`] immediately updates without requiring a restart:
//! - Every open top-level window of the running process (title bar, `Alt+Tab`, System Menu, and
//!   running Taskbar buttons via `SetClassLongPtrW`, `WM_SETICON`, and `SetWindowPos`, clearing
//!   any stale `PKEY_AppUserModel_RelaunchIconResource` override),
//! - A distinct per-icon `.ico` materialized under `%LOCALAPPDATA%\EcclesiaTube\icons\` so
//!   Windows bypasses path-keyed `IconCache` entries immediately without restarting Explorer,
//! - Installed `ecclesiatube.ico` beside `current_exe()`, matching Start Menu, Desktop, Pinned
//!   Taskbar, Pinned Start Menu, and `ImplicitAppShortcuts` `.lnk` shortcuts (including Ecclesia
//!   Tube uninstaller shortcuts, strictly never touching unrelated applications),
//! - Existing `HKCU` and `HKLM` Windows Uninstall `DisplayIcon` entries and `ecclesiatube://`
//!   protocol `DefaultIcon` keys, followed by `SHChangeNotify`.

use std::path::Path;
use std::sync::{
    OnceLock,
    atomic::{AtomicU16, Ordering},
};

use ecclesia_tube_core::{AppIconStyle, ICON_VARIANT_COUNT};

/// Canonical Windows display name matched in Uninstall registry entries.
pub const APP_DISPLAY_NAME: &str = "Ecclesia Tube";

/// Canonical Windows AppUserModelID shared across the app, shortcuts, and MSI installer.
pub const APP_USER_MODEL_ID: &str = "com.ecclesiasoft.ecclesiatube";

/// Stable Windows Installer `UpgradeCode` GUID shared with `platforms/windows/build-msi.ps1`.
pub const MSI_UPGRADE_CODE: &str = "{9B4D7E21-5C83-4F16-A2D4-7E91C3B85A10}";

/// Stable Inno Setup Uninstall subkey name shared with `platforms/windows/ecclesiatube.iss`.
pub const INNO_APP_ID: &str = "{9B4D7E21-5C83-4F16-A2D4-7E91C3B85A10}_is1";

/// Filename of the installed application `.ico` beside `ecclesiatube.exe`.
pub const INSTALLED_ICO_FILENAME: &str = "ecclesiatube.ico";

/// Process-wide active `RT_GROUP_ICON` resource ordinal (`1..=6`, default `1`).
static ACTIVE_RESOURCE_ID: AtomicU16 = AtomicU16::new(1);

/// Lock-free storage of each icon variant's static `.ico` payload so the serialized background
/// shell sync worker always materializes the latest user selection across rapid clicks.
static ICO_SLOTS: [OnceLock<&'static [u8]>; ICON_VARIANT_COUNT] =
    [const { OnceLock::new() }; ICON_VARIANT_COUNT];

/// Returns the currently active [`AppIconStyle`] for this process.
#[must_use]
pub fn active_icon() -> AppIconStyle {
    AppIconStyle::from_resource_id(ACTIVE_RESOURCE_ID.load(Ordering::Acquire))
        .unwrap_or(AppIconStyle::AluminumSapphire)
}

/// Records `style` as active in process state without touching OS windows or shell shortcuts.
pub fn set_active_icon_quiet(style: AppIconStyle) {
    ACTIVE_RESOURCE_ID.store(style.resource_id(), Ordering::Release);
}

/// Applies `style` (using embedded `RT_GROUP_ICON` resources with `ico_bytes` fallback) to every
/// open top-level OS window belonging to this process immediately, without shell shortcut sync.
pub fn apply_process_window_icons(style: AppIconStyle, ico_bytes: &'static [u8]) {
    let _ = ICO_SLOTS[style.slot_index()].set(ico_bytes);
    set_active_icon_quiet(style);
    #[cfg(target_os = "windows")]
    win::apply_to_all_process_windows(style, ico_bytes);
    #[cfg(not(target_os = "windows"))]
    let _ = (style, ico_bytes);
}

/// Re-applies the currently active [`AppIconStyle`] to all open process windows (for example when
/// opening a secondary Settings or Picture-in-Picture window).
pub fn apply_current_window_icons(ico_bytes: &'static [u8]) {
    let style = active_icon();
    apply_process_window_icons(style, ico_bytes);
}

/// Applies `style` live across all open process windows and, when `sync_shell_shortcuts` is
/// `true`, runs a serialized background shell sync updating the distinct user-local `.ico`,
/// installed `ecclesiatube.ico`, Start Menu / Desktop / Pinned Taskbar `.lnk` shortcuts,
/// Uninstall `DisplayIcon`, and `ecclesiatube://` protocol `DefaultIcon`.
pub fn apply_icon_os_wide(
    style: AppIconStyle,
    ico_bytes: &'static [u8],
    sync_shell_shortcuts: bool,
) {
    let _ = ICO_SLOTS[style.slot_index()].set(ico_bytes);
    set_active_icon_quiet(style);
    #[cfg(target_os = "windows")]
    {
        win::apply_to_all_process_windows(style, ico_bytes);
        if sync_shell_shortcuts {
            win::spawn_shell_icon_sync(ico_bytes);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = sync_shell_shortcuts;
}

/// Returns the distinct user-local `.ico` filename for `style`, such as
/// `ecclesiatube-icon-01-aluminum-sapphire.ico`.
#[must_use]
pub fn distinct_user_icon_filename(style: AppIconStyle) -> String {
    let stem = style.file_stem();
    let suffix = stem.strip_prefix("app-icon-").unwrap_or(stem);
    format!("ecclesiatube-icon-{suffix}.ico")
}

/// Formats a Windows shell icon resource location string (`"{exe_path},{shortcut_icon_index}"`).
#[must_use]
pub fn format_icon_resource_location(exe_path: &Path, style: AppIconStyle) -> String {
    format!("{},{}", exe_path.display(), style.shortcut_icon_index())
}

/// Compares `target_path`'s trailing filename case-insensitively against `expected_exe_name`.
#[cfg(any(target_os = "windows", test))]
fn same_exe_name(target_path: &str, expected_exe_name: &str) -> bool {
    let target_name = target_path.rsplit(['\\', '/']).next().unwrap_or("");
    !target_name.is_empty() && target_name.eq_ignore_ascii_case(expected_exe_name)
}

/// Returns `true` for Inno Setup uninstaller filenames (`unins000.exe`, `unins001.exe`, ...).
#[cfg(any(target_os = "windows", test))]
fn is_inno_uninstaller_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    let Some(mid) = lower
        .strip_prefix("unins")
        .and_then(|rest| rest.strip_suffix(".exe"))
    else {
        return false;
    };
    !mid.is_empty() && mid.bytes().all(|b| b.is_ascii_digit())
}

/// Splits a Windows path string into `(parent_dir, file_name)` handling both `\` and `/`.
#[cfg(any(target_os = "windows", test))]
fn split_path_components(path: &str) -> (&str, &str) {
    match path.rfind(['\\', '/']) {
        Some(idx) => (&path[..idx], &path[idx + 1..]),
        None => ("", path),
    }
}

/// Compares two directory paths case-insensitively with normalized separators and trailing slashes.
#[cfg(any(target_os = "windows", test))]
fn same_normalized_dir(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    let na = norm(a);
    let nb = norm(b);
    !na.is_empty() && na == nb
}

/// Returns `true` when shortcut `lnk` (targeting `target_path` with `target_args`) belongs to
/// Ecclesia Tube or its Inno Setup / MSI uninstaller, strictly never matching unrelated apps.
#[cfg(any(target_os = "windows", test))]
fn matches_app_or_uninstaller_shortcut(
    lnk: &Path,
    target_path: &str,
    target_args: &str,
    exe_path: &Path,
) -> bool {
    let Some(exe_str) = exe_path.to_str() else {
        return false;
    };
    let (exe_dir, exe_name) = split_path_components(exe_str);
    if exe_name.is_empty() {
        return false;
    }
    if same_exe_name(target_path, exe_name) {
        return true;
    }

    let lnk_name = lnk
        .to_str()
        .map(|s| split_path_components(s).1)
        .unwrap_or("");
    let is_our_uninstall_lnk = lnk_name.eq_ignore_ascii_case("Uninstall Ecclesia Tube.lnk");
    let (target_dir, target_name) = split_path_components(target_path);

    if is_inno_uninstaller_name(target_name) {
        if !exe_dir.is_empty() && same_normalized_dir(target_dir, exe_dir) {
            return true;
        }
        return is_our_uninstall_lnk;
    }

    if target_name.eq_ignore_ascii_case("msiexec.exe") {
        let args_upper = target_args.to_ascii_uppercase();
        if args_upper.contains(MSI_UPGRADE_CODE) {
            return true;
        }
        let is_uninstall_arg = args_upper.contains("/X") || args_upper.contains("-X");
        return is_our_uninstall_lnk && is_uninstall_arg;
    }

    false
}

#[cfg(target_os = "windows")]
mod win {
    use std::{
        ffi::{OsStr, c_void},
        os::windows::ffi::OsStrExt,
        path::{Path, PathBuf},
        ptr::NonNull,
        sync::Mutex,
    };

    use ecclesia_tube_core::AppIconStyle;

    use super::{
        APP_DISPLAY_NAME, ICO_SLOTS, INNO_APP_ID, INSTALLED_ICO_FILENAME, active_icon,
        distinct_user_icon_filename, format_icon_resource_location,
        matches_app_or_uninstaller_shortcut,
    };

    type Hwnd = *mut c_void;
    type Hinstance = *mut c_void;
    type Handle = *mut c_void;
    type Hkey = *mut c_void;
    type Bool = i32;
    type Hresult = i32;

    const IMAGE_ICON: u32 = 1;
    const LR_SHARED: u32 = 0x0000_8000;
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const SM_CXICON: i32 = 11;
    const SM_CYICON: i32 = 12;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;
    const GCLP_HICON: i32 = -14;
    const GCLP_HICONSM: i32 = -34;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const ICON_RES_VER: u32 = 0x0003_0000;

    const COINIT_APARTMENTTHREADED: u32 = 0x0000_0002;
    const CLSCTX_INPROC_SERVER: u32 = 0x0000_0001;
    const STGM_READWRITE: u32 = 0x0000_0002;
    const VT_EMPTY: u16 = 0;

    const SHCNE_UPDATEITEM: i32 = 0x0000_2000;
    const SHCNE_UPDATEDIR: i32 = 0x0000_1000;
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;
    const SHCNF_PATHW: u32 = 0x0005;
    const SHCNF_FLUSHNOWAIT: u32 = 0x2000;

    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const KEY_ENUMERATE_SUB_KEYS: u32 = 0x0008;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_NO_MORE_ITEMS: i32 = 259;

    /// Sign-extended `((HKEY)(ULONG_PTR)((LONG)0x80000001))` from `winreg.h`.
    const HKEY_CURRENT_USER_RAW: usize = (0x8000_0001u32 as i32 as isize) as usize;
    /// Sign-extended `((HKEY)(ULONG_PTR)((LONG)0x80000002))` from `winreg.h`.
    const HKEY_LOCAL_MACHINE_RAW: usize = (0x8000_0002u32 as i32 as isize) as usize;

    const UNINSTALL_ROOT_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

    /// Additional existing `HKCU` registry icon targets refreshed on live icon switch.
    const PROTOCOL_AND_APP_ICON_TARGETS: &[(&str, &str)] = &[
        (r"Software\Classes\ecclesiatube\DefaultIcon", ""),
        (
            r"Software\Classes\Applications\ecclesiatube.exe\DefaultIcon",
            "",
        ),
        (r"Software\EcclesiaTube\Capabilities", "ApplicationIcon"),
    ];

    /// Serializes background `.ico`, `.lnk`, and registry updates across rapid clicks.
    static SHELL_SYNC_LOCK: Mutex<()> = Mutex::new(());
    /// Process-lifetime cache of decoded fallback `HICON` handles (`(res_id, cx, cy, raw_hicon)`).
    static DECODED_HICONS: Mutex<Vec<(u16, i32, i32, usize)>> = Mutex::new(Vec::new());

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct Guid {
        _data1: u32,
        _data2: u16,
        _data3: u16,
        _data4: [u8; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct PropertyKey {
        _fmtid: Guid,
        _pid: u32,
    }

    #[repr(C, align(8))]
    pub(super) struct PropVariant {
        _vt: u16,
        _w_reserved1: u16,
        _w_reserved2: u16,
        _w_reserved3: u16,
        pub(super) _pwsz_val: *const u16,
        _pad: usize,
    }

    static CLSID_SHELL_LINK: Guid = Guid {
        _data1: 0x0002_1401,
        _data2: 0x0000,
        _data3: 0x0000,
        _data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    static IID_I_SHELL_LINK_W: Guid = Guid {
        _data1: 0x0002_14F9,
        _data2: 0x0000,
        _data3: 0x0000,
        _data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    static IID_I_PERSIST_FILE: Guid = Guid {
        _data1: 0x0000_010B,
        _data2: 0x0000,
        _data3: 0x0000,
        _data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    static IID_I_PROPERTY_STORE: Guid = Guid {
        _data1: 0x886D_8EEB,
        _data2: 0x8CF2,
        _data3: 0x4446,
        _data4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
    };

    static PKEY_APP_USER_MODEL_RELAUNCH_ICON_RESOURCE: PropertyKey = PropertyKey {
        _fmtid: Guid {
            _data1: 0x9F4C_2855,
            _data2: 0x9F79,
            _data3: 0x4B39,
            _data4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3],
        },
        _pid: 3,
    };

    #[repr(C)]
    struct IPropertyStore {
        vtbl: *const IPropertyStoreVtbl,
    }

    #[repr(C)]
    struct IPropertyStoreVtbl {
        _query_interface: unsafe extern "system" fn(
            *mut IPropertyStore,
            *const Guid,
            *mut *mut c_void,
        ) -> Hresult,
        _add_ref: unsafe extern "system" fn(*mut IPropertyStore) -> u32,
        release: unsafe extern "system" fn(*mut IPropertyStore) -> u32,
        _get_count: unsafe extern "system" fn(*mut IPropertyStore, *mut u32) -> Hresult,
        _get_at: unsafe extern "system" fn(*mut IPropertyStore, u32, *mut PropertyKey) -> Hresult,
        _get_value: unsafe extern "system" fn(
            *mut IPropertyStore,
            *const PropertyKey,
            *mut PropVariant,
        ) -> Hresult,
        set_value: unsafe extern "system" fn(
            *mut IPropertyStore,
            *const PropertyKey,
            *const PropVariant,
        ) -> Hresult,
        commit: unsafe extern "system" fn(*mut IPropertyStore) -> Hresult,
    }

    #[repr(C)]
    struct IShellLinkW {
        vtbl: *const IShellLinkWVtbl,
    }

    #[repr(C)]
    struct IShellLinkWVtbl {
        query_interface:
            unsafe extern "system" fn(*mut IShellLinkW, *const Guid, *mut *mut c_void) -> Hresult,
        _add_ref: unsafe extern "system" fn(*mut IShellLinkW) -> u32,
        release: unsafe extern "system" fn(*mut IShellLinkW) -> u32,
        get_path:
            unsafe extern "system" fn(*mut IShellLinkW, *mut u16, i32, *mut c_void, u32) -> Hresult,
        _get_id_list: unsafe extern "system" fn(*mut IShellLinkW, *mut *mut c_void) -> Hresult,
        _set_id_list: unsafe extern "system" fn(*mut IShellLinkW, *const c_void) -> Hresult,
        _get_description: unsafe extern "system" fn(*mut IShellLinkW, *mut u16, i32) -> Hresult,
        _set_description: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> Hresult,
        _get_working_directory:
            unsafe extern "system" fn(*mut IShellLinkW, *mut u16, i32) -> Hresult,
        _set_working_directory: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> Hresult,
        get_arguments: unsafe extern "system" fn(*mut IShellLinkW, *mut u16, i32) -> Hresult,
        _set_arguments: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> Hresult,
        _get_hotkey: unsafe extern "system" fn(*mut IShellLinkW, *mut u16) -> Hresult,
        _set_hotkey: unsafe extern "system" fn(*mut IShellLinkW, u16) -> Hresult,
        _get_show_cmd: unsafe extern "system" fn(*mut IShellLinkW, *mut i32) -> Hresult,
        _set_show_cmd: unsafe extern "system" fn(*mut IShellLinkW, i32) -> Hresult,
        _get_icon_location:
            unsafe extern "system" fn(*mut IShellLinkW, *mut u16, i32, *mut i32) -> Hresult,
        set_icon_location: unsafe extern "system" fn(*mut IShellLinkW, *const u16, i32) -> Hresult,
        _set_relative_path: unsafe extern "system" fn(*mut IShellLinkW, *const u16, u32) -> Hresult,
        _resolve: unsafe extern "system" fn(*mut IShellLinkW, Hwnd, u32) -> Hresult,
        _set_path: unsafe extern "system" fn(*mut IShellLinkW, *const u16) -> Hresult,
    }

    #[repr(C)]
    struct IPersistFile {
        vtbl: *const IPersistFileVtbl,
    }

    #[repr(C)]
    struct IPersistFileVtbl {
        _query_interface:
            unsafe extern "system" fn(*mut IPersistFile, *const Guid, *mut *mut c_void) -> Hresult,
        _add_ref: unsafe extern "system" fn(*mut IPersistFile) -> u32,
        release: unsafe extern "system" fn(*mut IPersistFile) -> u32,
        _get_class_id: unsafe extern "system" fn(*mut IPersistFile, *mut Guid) -> Hresult,
        _is_dirty: unsafe extern "system" fn(*mut IPersistFile) -> Hresult,
        load: unsafe extern "system" fn(*mut IPersistFile, *const u16, u32) -> Hresult,
        save: unsafe extern "system" fn(*mut IPersistFile, *const u16, Bool) -> Hresult,
        _save_completed: unsafe extern "system" fn(*mut IPersistFile, *const u16) -> Hresult,
        _get_cur_file: unsafe extern "system" fn(*mut IPersistFile, *mut *mut u16) -> Hresult,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> Hinstance;
        fn GetCurrentProcessId() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            cb: Option<unsafe extern "system" fn(Hwnd, isize) -> Bool>,
            lparam: isize,
        ) -> Bool;
        fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
        fn GetDpiForWindow(hwnd: Hwnd) -> u32;
        fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
        fn LoadImageW(
            hinst: Hinstance,
            name: *const u16,
            kind: u32,
            cx: i32,
            cy: i32,
            load_flags: u32,
        ) -> Handle;
        fn LookupIconIdFromDirectoryEx(
            presbits: *const u8,
            ficon: Bool,
            cxdesired: i32,
            cydesired: i32,
            flags: u32,
        ) -> i32;
        fn CreateIconFromResourceEx(
            presbits: *const u8,
            dwressize: u32,
            ficon: Bool,
            dwver: u32,
            cxdesired: i32,
            cydesired: i32,
            flags: u32,
        ) -> Handle;
        fn IsWindowVisible(hwnd: Hwnd) -> Bool;
        fn SetWindowPos(
            hwnd: Hwnd,
            hwnd_insert_after: Hwnd,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> Bool;
        fn SendMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
        #[cfg(target_pointer_width = "64")]
        fn SetClassLongPtrW(hwnd: Hwnd, index: i32, new_long: isize) -> usize;
        #[cfg(target_pointer_width = "32")]
        #[link_name = "SetClassLongW"]
        fn SetClassLongPtrW(hwnd: Hwnd, index: i32, new_long: isize) -> usize;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetPropertyStoreForWindow(
            hwnd: Hwnd,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> Hresult;
        fn SHChangeNotify(event_id: i32, flags: u32, item1: *const c_void, item2: *const c_void);
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, co_init: u32) -> Hresult;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> Hresult;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut Hkey,
        ) -> i32;
        fn RegEnumKeyExW(
            hkey: Hkey,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write_time: *mut c_void,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegCloseKey(hkey: Hkey) -> i32;
    }

    /// # Safety
    /// Implementors must be `#[repr(C)]` COM interfaces whose `release` delegates to
    /// `IUnknown::Release`.
    unsafe trait ComInterface {
        /// # Safety
        /// `this` must be a live, non-null COM interface pointer carrying an owned refcount.
        unsafe fn release(this: *mut Self);
    }

    // SAFETY: `IPropertyStore` is `#[repr(C)]` with a standard COM vtable whose slot 2 is `Release`.
    unsafe impl ComInterface for IPropertyStore {
        unsafe fn release(this: *mut Self) {
            // SAFETY: Caller guarantees `this` is a live COM `IPropertyStore` with an owned ref.
            unsafe {
                let _ = ((*(*this).vtbl).release)(this);
            }
        }
    }

    // SAFETY: `IShellLinkW` is `#[repr(C)]` with a standard COM vtable whose slot 2 is `Release`.
    unsafe impl ComInterface for IShellLinkW {
        unsafe fn release(this: *mut Self) {
            // SAFETY: Caller guarantees `this` is a live COM `IShellLinkW` with an owned ref.
            unsafe {
                let _ = ((*(*this).vtbl).release)(this);
            }
        }
    }

    // SAFETY: `IPersistFile` is `#[repr(C)]` with a standard COM vtable whose slot 2 is `Release`.
    unsafe impl ComInterface for IPersistFile {
        unsafe fn release(this: *mut Self) {
            // SAFETY: Caller guarantees `this` is a live COM `IPersistFile` with an owned ref.
            unsafe {
                let _ = ((*(*this).vtbl).release)(this);
            }
        }
    }

    struct ComGuard<T: ComInterface>(NonNull<T>);

    impl<T: ComInterface> ComGuard<T> {
        /// # Safety
        /// `ptr` must be null or a valid COM interface pointer whose refcount is transferred here.
        unsafe fn from_raw(ptr: *mut T) -> Option<Self> {
            NonNull::new(ptr).map(Self)
        }

        fn as_ptr(&self) -> *mut T {
            self.0.as_ptr()
        }
    }

    impl<T: ComInterface> Drop for ComGuard<T> {
        fn drop(&mut self) {
            // SAFETY: `self.0` owns one COM refcount handed to `from_raw`.
            unsafe {
                T::release(self.0.as_ptr());
            }
        }
    }

    struct ComApartmentGuard {
        should_uninit: bool,
    }

    impl ComApartmentGuard {
        fn init() -> Self {
            // SAFETY: Standard STA initialization on the dedicated background sync thread.
            let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
            Self {
                should_uninit: hr >= 0,
            }
        }
    }

    impl Drop for ComApartmentGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: Matches the successful `CoInitializeEx` call on this thread.
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct RegKeyGuard(Hkey);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an open registry key handle returned by `RegOpenKeyExW`.
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    struct EnumCtx<'a> {
        pid: u32,
        hinst: Hinstance,
        style: AppIconStyle,
        ico_bytes: &'a [u8],
    }

    fn wide_nul(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn hkey_current_user() -> Hkey {
        std::ptr::without_provenance_mut(HKEY_CURRENT_USER_RAW)
    }

    fn hkey_local_machine() -> Hkey {
        std::ptr::without_provenance_mut(HKEY_LOCAL_MACHINE_RAW)
    }

    pub(super) fn resolve_hicon(
        hinst: Hinstance,
        style: AppIconStyle,
        ico: &[u8],
        cx: i32,
        cy: i32,
    ) -> Handle {
        let res_id = style.resource_id();
        let resource_ordinal = std::ptr::without_provenance::<u16>(usize::from(res_id));
        if !hinst.is_null() {
            // SAFETY: `hinst` is the current module handle and `resource_ordinal` is an integer
            // `MAKEINTRESOURCEW(1..=6)` resource ID embedded by `build.rs`.
            let shared =
                unsafe { LoadImageW(hinst, resource_ordinal, IMAGE_ICON, cx, cy, LR_SHARED) };
            if !shared.is_null() {
                return shared;
            }
        }

        if let Ok(cache) = DECODED_HICONS.lock()
            && let Some(&(_, _, _, raw)) = cache
                .iter()
                .find(|&&(id, w, h, _)| id == res_id && w == cx && h == cy)
        {
            return std::ptr::without_provenance_mut(raw);
        }

        if ico.len() < 22 {
            return std::ptr::null_mut();
        }
        let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
        if ico.len() < 6 + count * 16 {
            return std::ptr::null_mut();
        }

        let mut best_entry: Option<(i32, usize, usize)> = None;
        for idx in 0..count {
            let base = 6 + idx * 16;
            let raw_w = ico[base];
            let side = if raw_w == 0 { 256 } else { i32::from(raw_w) };
            let size =
                u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                    as usize;
            let offset = u32::from_le_bytes([
                ico[base + 12],
                ico[base + 13],
                ico[base + 14],
                ico[base + 15],
            ]) as usize;
            if size == 0 || offset.saturating_add(size) > ico.len() {
                continue;
            }
            let replace = match best_entry {
                None => true,
                Some((best_side, _, _)) => {
                    if best_side < cx && side > best_side {
                        true
                    } else {
                        side >= cx && best_side >= cx && side < best_side
                    }
                }
            };
            if replace {
                best_entry = Some((side, offset, size));
            }
        }

        let created = if let Some((_, offset, size)) = best_entry
            && let Ok(size_u32) = u32::try_from(size)
        {
            // SAFETY: `offset + size <= ico.len()` was verified above, so `ico.as_ptr().add(offset)`
            // points to `size_u32` readable bytes of DIB/PNG icon data.
            unsafe {
                let h = CreateIconFromResourceEx(
                    ico.as_ptr().add(offset),
                    size_u32,
                    1,
                    ICON_RES_VER,
                    cx,
                    cy,
                    0,
                );
                if !h.is_null() {
                    h
                } else {
                    let dir_off = LookupIconIdFromDirectoryEx(ico.as_ptr(), 1, cx, cy, 0);
                    if dir_off > 0 && (dir_off as usize) < ico.len() {
                        let rem = ico.len() - (dir_off as usize);
                        CreateIconFromResourceEx(
                            ico.as_ptr().add(dir_off as usize),
                            u32::try_from(rem).unwrap_or(0),
                            1,
                            ICON_RES_VER,
                            cx,
                            cy,
                            0,
                        )
                    } else {
                        std::ptr::null_mut()
                    }
                }
            }
        } else {
            std::ptr::null_mut()
        };

        if !created.is_null()
            && let Ok(mut cache) = DECODED_HICONS.lock()
        {
            cache.push((res_id, cx, cy, created as usize));
        }
        created
    }

    pub(super) fn apply_to_all_process_windows(style: AppIconStyle, ico_bytes: &[u8]) {
        // SAFETY: `GetModuleHandleW(null)` and `GetCurrentProcessId()` are side-effect-free queries.
        let (hinst, pid) = unsafe { (GetModuleHandleW(std::ptr::null()), GetCurrentProcessId()) };
        let mut ctx = EnumCtx {
            pid,
            hinst,
            style,
            ico_bytes,
        };
        // SAFETY: `ctx` lives on this stack frame for the entire synchronous `EnumWindows` call.
        unsafe {
            let _ = EnumWindows(Some(enum_proc), (&raw mut ctx) as isize);
        }
    }

    unsafe extern "system" fn enum_proc(hwnd: Hwnd, lparam: isize) -> Bool {
        if lparam == 0 {
            return 0;
        }
        // SAFETY: `lparam` points to the live `EnumCtx` created in `apply_to_all_process_windows`.
        let ctx = unsafe { &*(lparam as *const EnumCtx<'_>) };
        let mut win_pid: u32 = 0;
        // SAFETY: `hwnd` is provided by Win32 `EnumWindows`; `win_pid` is a valid stack integer.
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, &raw mut win_pid);
        }
        if win_pid == ctx.pid {
            apply_to_hwnd(hwnd, ctx.hinst, ctx.style, ctx.ico_bytes);
        }
        1
    }

    fn apply_to_hwnd(hwnd: Hwnd, hinst: Hinstance, style: AppIconStyle, ico_bytes: &[u8]) {
        clear_window_relaunch_icon_override(hwnd);

        // SAFETY: `hwnd` is a top-level window belonging to this process.
        let raw_dpi = unsafe { GetDpiForWindow(hwnd) };
        let dpi = if raw_dpi == 0 { 96 } else { raw_dpi };

        // SAFETY: `GetSystemMetricsForDpi` takes standard metric constants and a valid DPI.
        let (big_cx, big_cy, sm_cx, sm_cy) = unsafe {
            (
                GetSystemMetricsForDpi(SM_CXICON, dpi).max(16),
                GetSystemMetricsForDpi(SM_CYICON, dpi).max(16),
                GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16),
                GetSystemMetricsForDpi(SM_CYSMICON, dpi).max(16),
            )
        };

        let hicon_big = resolve_hicon(hinst, style, ico_bytes, big_cx, big_cy);
        let hicon_small = resolve_hicon(hinst, style, ico_bytes, sm_cx, sm_cy);

        if !hicon_small.is_null() {
            // SAFETY: `hicon_small` is a valid shared/cached `HICON` handle for this process.
            unsafe {
                let _ = SetClassLongPtrW(hwnd, GCLP_HICONSM, hicon_small as isize);
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_SMALL, hicon_small as isize);
            }
        }
        if !hicon_big.is_null() {
            // SAFETY: `hicon_big` is a valid shared/cached `HICON` handle for this process.
            unsafe {
                let _ = SetClassLongPtrW(hwnd, GCLP_HICON, hicon_big as isize);
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_BIG, hicon_big as isize);
            }
        }

        // SAFETY: Redraws non-client window frame so title bar and taskbar icons refresh at once.
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let _ = SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    fn clear_window_relaunch_icon_override(hwnd: Hwnd) {
        let mut raw_store: *mut c_void = std::ptr::null_mut();
        // SAFETY: `SHGetPropertyStoreForWindow` writes an owned `IPropertyStore` into `raw_store`
        // when it returns a non-negative `HRESULT`.
        let hr = unsafe {
            SHGetPropertyStoreForWindow(hwnd, &raw const IID_I_PROPERTY_STORE, &raw mut raw_store)
        };
        if hr < 0 {
            return;
        }
        // SAFETY: `SHGetPropertyStoreForWindow` succeeded and transferred one COM reference.
        let Some(store_guard) = (unsafe { ComGuard::from_raw(raw_store.cast::<IPropertyStore>()) })
        else {
            return;
        };
        let empty_propvar = PropVariant {
            _vt: VT_EMPTY,
            _w_reserved1: 0,
            _w_reserved2: 0,
            _w_reserved3: 0,
            _pwsz_val: std::ptr::null(),
            _pad: 0,
        };
        let store = store_guard.as_ptr();
        // SAFETY: `store` is a live `IPropertyStore`; `empty_propvar` is a valid `VT_EMPTY` value.
        unsafe {
            let set_hr = ((*(*store).vtbl).set_value)(
                store,
                &raw const PKEY_APP_USER_MODEL_RELAUNCH_ICON_RESOURCE,
                &raw const empty_propvar,
            );
            if set_hr >= 0 {
                let _ = ((*(*store).vtbl).commit)(store);
            }
        }
    }

    pub(super) fn spawn_shell_icon_sync(fallback_ico: &'static [u8]) {
        if cfg!(test) {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("app-icon-shell-sync".to_owned())
            .spawn(move || {
                let Ok(_guard) = SHELL_SYNC_LOCK.lock() else {
                    log::warn!("app icon shell sync mutex poisoned; skipping shell update");
                    return;
                };
                let style = active_icon();
                let bytes = ICO_SLOTS[style.slot_index()]
                    .get()
                    .copied()
                    .unwrap_or(fallback_ico);
                sync_shell_artifacts(style, bytes);
            });
    }

    /// Materializes a distinct `.ico` file per [`AppIconStyle`] under
    /// `%LOCALAPPDATA%\EcclesiaTube\icons\ecclesiatube-icon-0X-<slug>.ico` so Windows Start Menu,
    /// Desktop, and Pinned Taskbar shortcuts bypass path-keyed `IconCache` entries immediately
    /// without restarting Explorer.
    fn materialize_user_local_style_ico(style: AppIconStyle, ico_bytes: &[u8]) -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .map(PathBuf::from)?;
        let icons_dir = base.join("EcclesiaTube").join("icons");
        std::fs::create_dir_all(&icons_dir).ok()?;
        let filename = distinct_user_icon_filename(style);
        let ico_file = icons_dir.join(&filename);
        let already_matches = std::fs::metadata(&ico_file)
            .map(|m| m.len() == ico_bytes.len() as u64)
            .unwrap_or(false);
        if !already_matches {
            let tmp = icons_dir.join(format!("{filename}.tmp"));
            std::fs::write(&tmp, ico_bytes).ok()?;
            if std::fs::rename(&tmp, &ico_file).is_err() {
                let _ = std::fs::copy(&tmp, &ico_file);
                let _ = std::fs::remove_file(&tmp);
            }
        }
        ico_file.is_file().then_some(ico_file)
    }

    fn sync_shell_artifacts(style: AppIconStyle, ico_bytes: &[u8]) {
        let Ok(exe_path) = std::env::current_exe() else {
            return;
        };
        let distinct_ico = materialize_user_local_style_ico(style, ico_bytes);
        sync_installed_ico_file(&exe_path, ico_bytes);

        let _com = ComApartmentGuard::init();
        sync_shell_shortcuts(&exe_path, distinct_ico.as_deref(), style);
        sync_existing_registry_icons(&exe_path, distinct_ico.as_deref(), style);

        // SAFETY: Standard Windows shell broadcast instructing Explorer to reload icon bindings.
        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED,
                SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    fn sync_installed_ico_file(exe_path: &Path, ico_bytes: &[u8]) {
        let Some(exe_dir) = exe_path.parent() else {
            return;
        };
        let ico_path = exe_dir.join(INSTALLED_ICO_FILENAME);
        if !ico_path.is_file() {
            return;
        }
        let tmp_path = exe_dir.join(format!("{INSTALLED_ICO_FILENAME}.tmp"));
        if std::fs::write(&tmp_path, ico_bytes).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
            return;
        }
        let replaced = if std::fs::rename(&tmp_path, &ico_path).is_ok() {
            true
        } else {
            let copied = std::fs::copy(&tmp_path, &ico_path).is_ok();
            let _ = std::fs::remove_file(&tmp_path);
            copied
        };
        if replaced {
            let ico_w = wide_nul(ico_path.as_os_str());
            // SAFETY: `ico_w` is NUL-terminated UTF-16 valid for the duration of `SHChangeNotify`.
            unsafe {
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                    ico_w.as_ptr().cast::<c_void>(),
                    std::ptr::null(),
                );
            }
        }
    }

    fn collect_lnk_files(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_file() {
                if path
                    .extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                {
                    out.push(path);
                }
            } else if depth > 0 && file_type.is_dir() {
                collect_lnk_files(&path, depth - 1, out);
            }
        }
    }

    fn shortcut_candidates() -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let base = PathBuf::from(appdata);
            collect_lnk_files(
                &base.join(r"Microsoft\Windows\Start Menu\Programs"),
                3,
                &mut out,
            );
            collect_lnk_files(
                &base.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"),
                1,
                &mut out,
            );
            collect_lnk_files(
                &base.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\StartMenu"),
                1,
                &mut out,
            );
            collect_lnk_files(
                &base.join(
                    r"Microsoft\Internet Explorer\Quick Launch\User Pinned\ImplicitAppShortcuts",
                ),
                2,
                &mut out,
            );
        }
        if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
            collect_lnk_files(
                &PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs"),
                3,
                &mut out,
            );
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            collect_lnk_files(&PathBuf::from(profile).join("Desktop"), 0, &mut out);
        }
        if let Some(public_dir) = std::env::var_os("PUBLIC") {
            collect_lnk_files(&PathBuf::from(public_dir).join("Desktop"), 0, &mut out);
        }
        out
    }

    fn sync_shell_shortcuts(exe_path: &Path, distinct_ico: Option<&Path>, style: AppIconStyle) {
        let (icon_target_w, icon_index) = match distinct_ico {
            Some(ico_path) => (wide_nul(ico_path.as_os_str()), 0),
            None => (wide_nul(exe_path.as_os_str()), style.shortcut_icon_index()),
        };
        for lnk in shortcut_candidates() {
            update_one_shortcut(&lnk, exe_path, &icon_target_w, icon_index);
        }
    }

    fn decode_utf16_z(buf: &[u16]) -> String {
        let end = buf.iter().position(|&ch| ch == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn update_one_shortcut(lnk: &Path, exe_path: &Path, icon_w: &[u16], icon_index: i32) {
        let mut raw_link: *mut c_void = std::ptr::null_mut();
        // SAFETY: Standard COM `CoCreateInstance` for `CLSID_ShellLink` on this STA thread.
        let hr = unsafe {
            CoCreateInstance(
                &raw const CLSID_SHELL_LINK,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &raw const IID_I_SHELL_LINK_W,
                &raw mut raw_link,
            )
        };
        if hr < 0 {
            return;
        }
        // SAFETY: `CoCreateInstance` succeeded and transferred one owned `IShellLinkW` ref.
        let Some(link_guard) = (unsafe { ComGuard::from_raw(raw_link.cast::<IShellLinkW>()) })
        else {
            return;
        };
        let link = link_guard.as_ptr();

        let mut raw_persist: *mut c_void = std::ptr::null_mut();
        // SAFETY: `link` is a live `IShellLinkW` supporting `IPersistFile`.
        let qi_hr = unsafe {
            ((*(*link).vtbl).query_interface)(
                link,
                &raw const IID_I_PERSIST_FILE,
                &raw mut raw_persist,
            )
        };
        if qi_hr < 0 {
            return;
        }
        // SAFETY: `QueryInterface` succeeded and transferred one owned `IPersistFile` ref.
        let Some(persist_guard) =
            (unsafe { ComGuard::from_raw(raw_persist.cast::<IPersistFile>()) })
        else {
            return;
        };
        let persist = persist_guard.as_ptr();

        let lnk_w = wide_nul(lnk.as_os_str());
        // SAFETY: `persist` is live and `lnk_w` is NUL-terminated UTF-16.
        let load_hr = unsafe { ((*(*persist).vtbl).load)(persist, lnk_w.as_ptr(), STGM_READWRITE) };
        if load_hr < 0 {
            return;
        }

        let mut target_buf = [0u16; 1024];
        // SAFETY: `target_buf` is a writable UTF-16 buffer of length `1024`.
        let path_hr = unsafe {
            ((*(*link).vtbl).get_path)(
                link,
                target_buf.as_mut_ptr(),
                i32::try_from(target_buf.len()).unwrap_or(1024),
                std::ptr::null_mut(),
                0,
            )
        };
        if path_hr < 0 {
            return;
        }
        let target = decode_utf16_z(&target_buf);

        let mut args_buf = [0u16; 1024];
        // SAFETY: `args_buf` is a writable UTF-16 buffer of length `1024`.
        let args_hr = unsafe {
            ((*(*link).vtbl).get_arguments)(
                link,
                args_buf.as_mut_ptr(),
                i32::try_from(args_buf.len()).unwrap_or(1024),
            )
        };
        let args = if args_hr >= 0 {
            decode_utf16_z(&args_buf)
        } else {
            String::new()
        };

        if !matches_app_or_uninstaller_shortcut(lnk, &target, &args, exe_path) {
            return;
        }

        // SAFETY: `link` and `persist` are live; `icon_w` is NUL-terminated UTF-16.
        let saved = unsafe {
            let icon_hr = ((*(*link).vtbl).set_icon_location)(link, icon_w.as_ptr(), icon_index);
            icon_hr >= 0 && ((*(*persist).vtbl).save)(persist, std::ptr::null(), 1) >= 0
        };
        if saved {
            // SAFETY: Notify Explorer that the shortcut and its parent directory changed.
            unsafe {
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                    lnk_w.as_ptr().cast::<c_void>(),
                    std::ptr::null(),
                );
                if let Some(parent) = lnk.parent() {
                    let parent_w = wide_nul(parent.as_os_str());
                    SHChangeNotify(
                        SHCNE_UPDATEDIR,
                        SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                        parent_w.as_ptr().cast::<c_void>(),
                        std::ptr::null(),
                    );
                }
            }
        }
    }

    fn read_reg_string(hkey: Hkey, value_name: &str) -> Option<String> {
        let value_w = wide_nul(OsStr::new(value_name));
        let mut kind: u32 = 0;
        let mut byte_len: u32 = 0;
        // SAFETY: First `RegQueryValueExW` call queries required buffer byte length.
        let probe = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null_mut(),
                &raw mut kind,
                std::ptr::null_mut(),
                &raw mut byte_len,
            )
        };
        if probe != ERROR_SUCCESS || (kind != REG_SZ && kind != REG_EXPAND_SZ) || byte_len < 2 {
            return None;
        }
        let u16_len = (byte_len as usize).div_ceil(2);
        let mut buf = vec![0u16; u16_len];
        let mut out_bytes = u32::try_from(buf.len().saturating_mul(2)).ok()?;
        // SAFETY: `buf` has capacity for `out_bytes` bytes of UTF-16 data.
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null_mut(),
                &raw mut kind,
                buf.as_mut_ptr().cast::<u8>(),
                &raw mut out_bytes,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let written_units = (out_bytes as usize) / 2;
        Some(decode_utf16_z(&buf[..written_units.min(buf.len())]))
    }

    fn write_reg_sz_if_key_exists(root_key: Hkey, subkey: &str, value_name: &str, data_w: &[u16]) {
        let Some(cb_data) =
            u32::try_from(data_w.len().saturating_mul(std::mem::size_of::<u16>())).ok()
        else {
            return;
        };
        let subkey_w = wide_nul(OsStr::new(subkey));
        let mut raw_key: Hkey = std::ptr::null_mut();
        // SAFETY: `subkey_w` is NUL-terminated UTF-16; `raw_key` receives the opened handle.
        let open_status = unsafe {
            RegOpenKeyExW(
                root_key,
                subkey_w.as_ptr(),
                0,
                KEY_SET_VALUE,
                &raw mut raw_key,
            )
        };
        if open_status != ERROR_SUCCESS || raw_key.is_null() {
            return;
        }
        let key_guard = RegKeyGuard(raw_key);
        let value_w = wide_nul(OsStr::new(value_name));
        let value_ptr = if value_name.is_empty() {
            std::ptr::null()
        } else {
            value_w.as_ptr()
        };
        // SAFETY: `key_guard.0` is open for `KEY_SET_VALUE` and `data_w` is `cb_data` bytes long.
        unsafe {
            let _ = RegSetValueExW(
                key_guard.0,
                value_ptr,
                0,
                REG_SZ,
                data_w.as_ptr().cast::<u8>(),
                cb_data,
            );
        }
    }

    fn sync_uninstall_hive(root_key: Hkey, data_w: &[u16]) {
        let uninstall_root_w = wide_nul(OsStr::new(UNINSTALL_ROOT_SUBKEY));
        let mut raw_parent: Hkey = std::ptr::null_mut();
        // SAFETY: Opens standard Windows `Uninstall` parent key for subkey enumeration.
        let status = unsafe {
            RegOpenKeyExW(
                root_key,
                uninstall_root_w.as_ptr(),
                0,
                KEY_ENUMERATE_SUB_KEYS,
                &raw mut raw_parent,
            )
        };
        if status != ERROR_SUCCESS || raw_parent.is_null() {
            return;
        }
        let parent_guard = RegKeyGuard(raw_parent);
        let mut matching_subkeys = Vec::new();
        let mut index: u32 = 0;

        loop {
            let mut name_buf = [0u16; 260];
            let mut name_len = u32::try_from(name_buf.len()).unwrap_or(260);
            // SAFETY: `parent_guard.0` is open for enumeration and `name_buf` holds `name_len` UTF-16 units.
            let enum_status = unsafe {
                RegEnumKeyExW(
                    parent_guard.0,
                    index,
                    name_buf.as_mut_ptr(),
                    &raw mut name_len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if enum_status == ERROR_NO_MORE_ITEMS {
                break;
            }
            index = index.saturating_add(1);
            if enum_status != ERROR_SUCCESS {
                continue;
            }
            let subkey_name = String::from_utf16_lossy(&name_buf[..(name_len as usize).min(260)]);
            let full_subkey = format!(r"{UNINSTALL_ROOT_SUBKEY}\{subkey_name}");

            if subkey_name.eq_ignore_ascii_case(INNO_APP_ID) {
                matching_subkeys.push(full_subkey);
                continue;
            }

            let subkey_w = wide_nul(OsStr::new(&full_subkey));
            let mut raw_child: Hkey = std::ptr::null_mut();
            // SAFETY: Opens enumerated subkey read-only to inspect its `DisplayName` value.
            let child_status = unsafe {
                RegOpenKeyExW(
                    root_key,
                    subkey_w.as_ptr(),
                    0,
                    KEY_QUERY_VALUE,
                    &raw mut raw_child,
                )
            };
            if child_status != ERROR_SUCCESS || raw_child.is_null() {
                continue;
            }
            let child_guard = RegKeyGuard(raw_child);
            if read_reg_string(child_guard.0, "DisplayName")
                .is_some_and(|name| name.eq_ignore_ascii_case(APP_DISPLAY_NAME))
            {
                matching_subkeys.push(full_subkey);
            }
        }

        for subkey in matching_subkeys {
            write_reg_sz_if_key_exists(root_key, &subkey, "DisplayIcon", data_w);
        }
    }

    fn sync_existing_registry_icons(
        exe_path: &Path,
        distinct_ico: Option<&Path>,
        style: AppIconStyle,
    ) {
        let location = match distinct_ico {
            Some(ico_path) => format!("{},0", ico_path.display()),
            None => format_icon_resource_location(exe_path, style),
        };
        let data_w = wide_nul(OsStr::new(&location));

        for root_key in [hkey_current_user(), hkey_local_machine()] {
            sync_uninstall_hive(root_key, &data_w);
        }
        for &(subkey, value_name) in PROTOCOL_AND_APP_ICON_TARGETS {
            write_reg_sz_if_key_exists(hkey_current_user(), subkey, value_name, &data_w);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const TEST_ICO_01: &[u8] =
        include_bytes!("../../../platforms/windows/app_icons/app-icon-01-aluminum-sapphire.ico");
    const TEST_ICO_02: &[u8] =
        include_bytes!("../../../platforms/windows/app_icons/app-icon-02-satin-gold-onyx.ico");
    const TEST_ICO_03: &[u8] =
        include_bytes!("../../../platforms/windows/app_icons/app-icon-03-silver-ruby-pearl.ico");
    const TEST_ICO_04: &[u8] =
        include_bytes!("../../../platforms/windows/app_icons/app-icon-04-titanium-jade.ico");
    const TEST_ICO_05: &[u8] =
        include_bytes!("../../../platforms/windows/app_icons/app-icon-05-aluminum-amethyst.ico");
    const TEST_ICO_06: &[u8] =
        include_bytes!("../../../platforms/windows/app_icons/app-icon-06-studio-cinema.ico");

    const fn test_ico_for(style: AppIconStyle) -> &'static [u8] {
        match style {
            AppIconStyle::AluminumSapphire => TEST_ICO_01,
            AppIconStyle::SatinGoldOnyx => TEST_ICO_02,
            AppIconStyle::SilverRubyPearl => TEST_ICO_03,
            AppIconStyle::TitaniumJade => TEST_ICO_04,
            AppIconStyle::AluminumAmethyst => TEST_ICO_05,
            AppIconStyle::StudioCinema => TEST_ICO_06,
        }
    }

    #[test]
    fn distinct_filenames_and_resource_locations_cover_all_six_v4_icons() {
        let mut seen_names = HashSet::new();
        let exe = Path::new(r"D:\Program Files\Ecclesia Tube\ecclesiatube.exe");

        for style in AppIconStyle::ALL {
            let filename = distinct_user_icon_filename(style);
            assert!(filename.starts_with("ecclesiatube-icon-0"));
            assert!(filename.ends_with(".ico"));
            assert!(seen_names.insert(filename));

            let loc = format_icon_resource_location(exe, style);
            if style == AppIconStyle::AluminumSapphire {
                assert_eq!(loc, r"D:\Program Files\Ecclesia Tube\ecclesiatube.exe,0");
            } else {
                let expected = format!(
                    r"D:\Program Files\Ecclesia Tube\ecclesiatube.exe,-{}",
                    style.resource_id()
                );
                assert_eq!(loc, expected);
            }
        }
        assert_eq!(seen_names.len(), ICON_VARIANT_COUNT);
    }

    #[test]
    fn shortcut_and_uninstaller_matching_is_exact_and_never_touches_unrelated_apps() {
        let exe = Path::new(r"D:\Program Files\Ecclesia Tube\ecclesiatube.exe");

        assert!(matches_app_or_uninstaller_shortcut(
            Path::new(r"D:\StartMenu\Ecclesia Tube.lnk"),
            r"D:\Program Files\Ecclesia Tube\ecclesiatube.exe",
            "",
            exe
        ));
        assert!(matches_app_or_uninstaller_shortcut(
            Path::new(r"D:\Desktop\Ecclesia Tube.lnk"),
            "D:/Apps/ECCLESIATUBE.EXE",
            "",
            exe
        ));
        assert!(!matches_app_or_uninstaller_shortcut(
            Path::new(r"D:\StartMenu\CLI.lnk"),
            r"D:\Program Files\Ecclesia Tube\bin\ecclesiatube-cli.exe",
            "",
            exe
        ));

        // Inno Setup uninstaller in same install directory or explicitly named shortcut.
        let our_unins_lnk = Path::new(r"D:\StartMenu\Ecclesia Tube\Uninstall Ecclesia Tube.lnk");
        let other_unins_lnk = Path::new(r"D:\StartMenu\Other App\Uninstall Other App.lnk");
        assert!(matches_app_or_uninstaller_shortcut(
            our_unins_lnk,
            r"D:\Program Files\Ecclesia Tube\unins000.exe",
            "",
            exe
        ));
        assert!(matches_app_or_uninstaller_shortcut(
            Path::new(r"D:\StartMenu\CustomUninstall.lnk"),
            r"d:/Program Files/Ecclesia Tube/UNINS001.EXE",
            "",
            exe
        ));
        assert!(matches_app_or_uninstaller_shortcut(
            our_unins_lnk,
            r"D:\AltInstall\Ecclesia Tube\unins000.exe",
            "",
            exe
        ));
        assert!(!matches_app_or_uninstaller_shortcut(
            other_unins_lnk,
            r"D:\Program Files\Other App\unins000.exe",
            "",
            exe
        ));

        // MSI msiexec.exe uninstaller shortcuts match ONLY our shortcut or UpgradeCode.
        assert!(matches_app_or_uninstaller_shortcut(
            our_unins_lnk,
            r"D:\Windows\System32\msiexec.exe",
            "/x {11111111-2222-3333-4444-555555555555}",
            exe
        ));
        assert!(matches_app_or_uninstaller_shortcut(
            Path::new(r"D:\StartMenu\Remove.lnk"),
            r"D:\Windows\System32\msiexec.exe",
            &format!("/x {MSI_UPGRADE_CODE}"),
            exe
        ));
        assert!(!matches_app_or_uninstaller_shortcut(
            other_unins_lnk,
            r"D:\Windows\System32\msiexec.exe",
            "/x {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}",
            exe
        ));
    }

    #[test]
    fn all_six_v4_ico_files_have_valid_eleven_frame_headers() {
        for style in AppIconStyle::ALL {
            let ico = test_ico_for(style);
            assert!(
                ico.len() > 22 && ico[..4] == [0, 0, 1, 0],
                "invalid ICO header for {style:?}"
            );
            let count = u16::from_le_bytes([ico[4], ico[5]]);
            assert_eq!(count, 11, "expected 11 DPI frames for {style:?}");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn win32_com_abi_layouts_and_all_six_v4_hicons_resolve_at_all_sizes() {
        assert_eq!(std::mem::size_of::<win::Guid>(), 16);
        assert_eq!(std::mem::size_of::<win::PropertyKey>(), 20);
        assert_eq!(std::mem::align_of::<win::PropVariant>(), 8);
        assert_eq!(std::mem::offset_of!(win::PropVariant, _pwsz_val), 8);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<win::PropVariant>(), 24);

        for side in [16, 24, 32, 48] {
            let mut seen = HashSet::new();
            for style in AppIconStyle::ALL {
                let ico = test_ico_for(style);
                let hicon = win::resolve_hicon(std::ptr::null_mut(), style, ico, side, side);
                assert!(
                    !hicon.is_null(),
                    "resolve_hicon({side}x{side}) returned null for {style:?}"
                );
                assert!(
                    seen.insert(hicon as usize),
                    "expected distinct HICON for {style:?} at {side}px"
                );
            }
            assert_eq!(seen.len(), ICON_VARIANT_COUNT);
        }
    }
}
