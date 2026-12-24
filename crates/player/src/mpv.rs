//! Dynamic `libmpv` 0.42+ FFI playback backend via `libloading`.
//!
//! Searches managed runtime packs, executable directory, system `PATH`, and common OS install
//! folders for `libmpv`, binds the C client API dynamically with RAII lifetime management, and
//! implements [`PlayerBackend`] plus pitch preservation, loudness normalization, volume boost up
//! to `10.0x` (`1000%`), bass boost, limiter, real-time video color/tone filters, horizontal flip
//! and 90-degree rotation, fine playback speed (`0.07x..=16.0x`), whole-video and counted A-B
//! loops, track switching, external `.srt`/`.vtt` subtitles, hardware decode (`hwdec=auto-copy`),
//! screenshots, and Stats for Nerds telemetry.

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;

use ecclesia_tube_core::{
    AbLoopRange, AudioEnhancementSettings, AudioTrack, MediaQuality, MuteMode, PlaybackSnapshot,
    PlaybackState, PlayerBackend, PlayerCapabilities, PlayerEngineKind, PlayerError,
    StreamFormatMode, StreamManifest, VideoCodecPreference, VideoFilterSettings,
    VideoTransformSettings,
};
use ecclesia_tube_packs::{
    BinarySearchPolicy, PackManager, RuntimeBinary, discover_binary_with_override,
};
use libloading::Library;

use crate::PlayerCoordinatorError;
use crate::telemetry::{PlayerTelemetry, select_media_streams_with_prefs};

/// Minimum `libmpv` client API version (`2.0` -> `(2 << 16)` = `0x0002_0000`).
pub const MPV_API_VERSION_MIN: u64 = 2 << 16;

/// Minimum supported fine playback speed multiplier (`0.07x`).
pub const MIN_PLAYBACK_RATE: f32 = 0.07;

/// Maximum supported fine playback speed multiplier (`16.0x`).
pub const MAX_PLAYBACK_RATE: f32 = 16.0;

/// Minimum volume boost gain multiplier (`1.0x` / `100%`).
pub const MIN_VOLUME_BOOST: f32 = 1.0;

/// Maximum volume boost gain multiplier (`10.0x` / `1000%`).
pub const MAX_VOLUME_BOOST: f32 = 10.0;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_START_FILE: c_int = 6;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_SEEK: c_int = 20;
const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

/// Platform shared library filenames checked when discovering `libmpv`.
#[cfg(target_os = "windows")]
pub(crate) const LIBMPV_FILENAMES: &[&str] =
    &["libmpv-2.dll", "mpv-2.dll", "libmpv.dll", "mpv-1.dll"];
#[cfg(target_os = "macos")]
pub(crate) const LIBMPV_FILENAMES: &[&str] = &["libmpv.2.dylib", "libmpv.dylib"];
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
pub(crate) const LIBMPV_FILENAMES: &[&str] = &["libmpv.so.2", "libmpv.so"];

/// Allowed file extensions for external subtitle loading.
const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "vtt", "ass", "ssa", "sub", "ttml"];

/// Configuration passed when creating a dynamic [`MpvBackend`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpvConfig {
    /// Optional explicit shared library path overriding automatic discovery.
    pub library_path: Option<PathBuf>,
    /// Optional root directory containing installed runtime packs (`packs/libmpv`).
    pub packs_dir: Option<PathBuf>,
    /// Hardware decode policy passed to `hwdec` (default `"auto-copy"` for BGRA frame readback).
    pub hwdec: String,
    /// Video output driver passed to `vo` (default `"libmpv"` for embedded Direct2D rendering).
    pub video_output: String,
    /// Preferred stream transport format mode.
    pub format_mode: StreamFormatMode,
    /// Preferred adaptive video codec family.
    pub preferred_codec: VideoCodecPreference,
    /// Prefer `<= 30 fps` streams over 50/60 fps streams.
    pub disable_high_framerate: bool,
    /// Custom HTTP headers forwarded via `http-header-fields`.
    pub http_headers: Vec<(String, String)>,
    /// Optional HTTP or SOCKS5 proxy URL forwarded via `http-proxy`.
    pub proxy_url: Option<String>,
    /// Preserve audio pitch when playback speed differs from `1.0x`.
    pub preserve_pitch: bool,
    /// Enable dynamic audio loudness normalization (`af=dynaudnorm`).
    pub loudness_normalization: bool,
}

impl Default for MpvConfig {
    fn default() -> Self {
        Self {
            library_path: None,
            packs_dir: None,
            hwdec: "auto-copy".to_owned(),
            video_output: "libmpv".to_owned(),
            format_mode: StreamFormatMode::AdaptiveDash,
            preferred_codec: VideoCodecPreference::Auto,
            disable_high_framerate: false,
            http_headers: Vec::new(),
            proxy_url: None,
            preserve_pitch: true,
            loudness_normalization: false,
        }
    }
}

/// High-level player lifecycle event drained from `mpv_wait_event`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpvPlayerEvent {
    /// Media load started.
    StartFile,
    /// Media headers loaded and decoding is ready.
    FileLoaded,
    /// Playback reached end-of-file or stopped.
    EndFile,
    /// Seek initiated.
    Seek,
    /// Playback resumed after buffering or seek.
    PlaybackRestart,
    /// Observed property changed.
    PropertyChange,
    /// Engine requested shutdown.
    Shutdown,
}

#[repr(C)]
struct MpvHandle {
    _opaque: [u8; 0],
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    _error: c_int,
    _reply_userdata: u64,
    _data: *mut c_void,
}

type FnClientApiVersion = unsafe extern "C" fn() -> c_ulong;
type FnCreate = unsafe extern "C" fn() -> *mut MpvHandle;
type FnInitialize = unsafe extern "C" fn(*mut MpvHandle) -> c_int;
type FnSetOptionString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnSetPropertyString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnGetPropertyString = unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char;
type FnSetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnGetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnCommand = unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int;
type FnWaitEvent = unsafe extern "C" fn(*mut MpvHandle, c_double) -> *const MpvEvent;
type FnFree = unsafe extern "C" fn(*mut c_void);
type FnTerminateDestroy = unsafe extern "C" fn(*mut MpvHandle);

struct MpvFnTable {
    client_api_version: FnClientApiVersion,
    create: FnCreate,
    initialize: FnInitialize,
    set_option_string: FnSetOptionString,
    set_property_string: FnSetPropertyString,
    get_property_string: FnGetPropertyString,
    set_property: FnSetProperty,
    get_property: FnGetProperty,
    command: FnCommand,
    wait_event: FnWaitEvent,
    free: FnFree,
    terminate_destroy: FnTerminateDestroy,
}

struct MpvLibrary {
    fns: MpvFnTable,
    resolved_path: PathBuf,
    // Keep the loaded OS library alive for as long as any handle or fn pointer uses it.
    _library: Library,
}

impl MpvLibrary {
    fn load(candidate: &Path) -> Result<Arc<Self>, PlayerCoordinatorError> {
        log::debug!("loading libmpv shared library from {}", candidate.display());
        // SAFETY: Loading a dynamic shared library invokes standard OS dynamic loader init.
        let library = unsafe { Library::new(candidate) }.map_err(|err| {
            PlayerCoordinatorError::LibmpvLoad {
                path: candidate.to_path_buf(),
                detail: err.to_string(),
            }
        })?;

        let map_sym_err = |sym: &str, err: libloading::Error| PlayerCoordinatorError::LibmpvLoad {
            path: candidate.to_path_buf(),
            detail: format!("missing symbol `{sym}`: {err}"),
        };

        // SAFETY: Every symbol signature matches the stable `mpv/client.h` C ABI for libmpv 0.35+.
        let fns = unsafe {
            let client_api_version: FnClientApiVersion = *library
                .get::<FnClientApiVersion>(b"mpv_client_api_version\0")
                .map_err(|e| map_sym_err("mpv_client_api_version", e))?;
            let create: FnCreate = *library
                .get::<FnCreate>(b"mpv_create\0")
                .map_err(|e| map_sym_err("mpv_create", e))?;
            let initialize: FnInitialize = *library
                .get::<FnInitialize>(b"mpv_initialize\0")
                .map_err(|e| map_sym_err("mpv_initialize", e))?;
            let set_option_string: FnSetOptionString = *library
                .get::<FnSetOptionString>(b"mpv_set_option_string\0")
                .map_err(|e| map_sym_err("mpv_set_option_string", e))?;
            let set_property_string: FnSetPropertyString = *library
                .get::<FnSetPropertyString>(b"mpv_set_property_string\0")
                .map_err(|e| map_sym_err("mpv_set_property_string", e))?;
            let get_property_string: FnGetPropertyString = *library
                .get::<FnGetPropertyString>(b"mpv_get_property_string\0")
                .map_err(|e| map_sym_err("mpv_get_property_string", e))?;
            let set_property: FnSetProperty = *library
                .get::<FnSetProperty>(b"mpv_set_property\0")
                .map_err(|e| map_sym_err("mpv_set_property", e))?;
            let get_property: FnGetProperty = *library
                .get::<FnGetProperty>(b"mpv_get_property\0")
                .map_err(|e| map_sym_err("mpv_get_property", e))?;
            let command: FnCommand = *library
                .get::<FnCommand>(b"mpv_command\0")
                .map_err(|e| map_sym_err("mpv_command", e))?;
            let wait_event: FnWaitEvent = *library
                .get::<FnWaitEvent>(b"mpv_wait_event\0")
                .map_err(|e| map_sym_err("mpv_wait_event", e))?;
            let free: FnFree = *library
                .get::<FnFree>(b"mpv_free\0")
                .map_err(|e| map_sym_err("mpv_free", e))?;
            let terminate_destroy: FnTerminateDestroy = *library
                .get::<FnTerminateDestroy>(b"mpv_terminate_destroy\0")
                .map_err(|e| map_sym_err("mpv_terminate_destroy", e))?;

            MpvFnTable {
                client_api_version,
                create,
                initialize,
                set_option_string,
                set_property_string,
                get_property_string,
                set_property,
                get_property,
                command,
                wait_event,
                free,
                terminate_destroy,
            }
        };

        Ok(Arc::new(Self {
            fns,
            resolved_path: candidate.to_path_buf(),
            _library: library,
        }))
    }
}

struct MpvHandleGuard {
    raw: NonNull<MpvHandle>,
    lib: Arc<MpvLibrary>,
}

// SAFETY: Per libmpv `client.h`, `mpv_handle` is explicitly thread-safe and may be moved across
// threads as long as exclusive ownership is upheld (enforced by Rust's `&mut self` rules).
unsafe impl Send for MpvHandleGuard {}

impl Drop for MpvHandleGuard {
    fn drop(&mut self) {
        // SAFETY: `self.raw` is a live handle owned exclusively by this guard, and `self.lib`
        // keeps the shared library mapped until after `mpv_terminate_destroy` completes.
        unsafe {
            (self.lib.fns.terminate_destroy)(self.raw.as_ptr());
        }
    }
}

/// Maps a normalized `[0.0..=2.0]` filter multiplier (neutral `1.0`) to `libmpv`'s `[-100..=100]`
/// integer scale used by `brightness`, `contrast`, and `saturation`.
#[must_use]
pub fn map_filter_multiplier_to_mpv(multiplier: f32) -> i64 {
    let safe = if multiplier.is_finite() {
        multiplier.clamp(0.0, 2.0)
    } else {
        1.0
    };
    ((safe - 1.0) * 100.0).round() as i64
}

/// Maps a hue angle in degrees (`-180.0..=180.0`, neutral `0.0`) to `libmpv`'s `[-100..=100]`
/// integer `hue` property range.
#[must_use]
pub fn map_hue_deg_to_mpv(hue_deg: f32) -> i64 {
    let safe = if hue_deg.is_finite() {
        hue_deg.clamp(-180.0, 180.0)
    } else {
        0.0
    };
    ((safe / 180.0) * 100.0).round() as i64
}

/// Builds the comma-separated `libmpv` `vf` video filter chain for active transform and shader
/// effects (`hflip`, Gaussian blur, grayscale blend, sepia matrix, color invert).
#[must_use]
pub fn build_mpv_video_filter_chain(
    filters: &VideoFilterSettings,
    transform: &VideoTransformSettings,
) -> String {
    let mut parts = Vec::new();
    if transform.flip_horizontal {
        parts.push("hflip".to_owned());
    }
    if transform.flip_vertical {
        parts.push("vflip".to_owned());
    }
    if filters.enabled {
        let blur = if filters.blur_px.is_finite() {
            filters.blur_px.clamp(0.0, 10.0)
        } else {
            0.0
        };
        if blur > 0.05 {
            parts.push(format!("lavfi=[gblur=sigma={blur:.2}]"));
        }

        let gray = if filters.grayscale.is_finite() {
            filters.grayscale.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if gray > 0.01 {
            let sat = (1.0 - gray).clamp(0.0, 1.0);
            parts.push(format!("lavfi=[hue=s={sat:.3}]"));
        }

        let sepia = if filters.sepia.is_finite() {
            filters.sepia.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if sepia > 0.01 {
            let keep = 1.0 - sepia;
            let rr = keep + sepia * 0.393;
            let rg = sepia * 0.769;
            let rb = sepia * 0.189;
            let gr = sepia * 0.349;
            let gg = keep + sepia * 0.686;
            let gb = sepia * 0.168;
            let br = sepia * 0.272;
            let bg = sepia * 0.534;
            let bb = keep + sepia * 0.131;
            parts.push(format!(
                "lavfi=[colorchannelmixer={rr:.3}:{rg:.3}:{rb:.3}:0:{gr:.3}:{gg:.3}:{gb:.3}:0:{br:.3}:{bg:.3}:{bb:.3}]"
            ));
        }

        let invert = if filters.invert.is_finite() {
            filters.invert.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if invert > 0.5 {
            parts.push("lavfi=[negate]".to_owned());
        }
    }
    parts.join(",")
}

/// Builds the comma-separated `libmpv` `af` audio filter chain combining low-shelf bass boost,
/// dynamic loudness normalization (`dynaudnorm`), anti-clipping limiter (`alimiter`), and
/// optional silence removal (`silenceremove`).
#[must_use]
pub fn build_mpv_audio_filter_chain_full(
    audio: &AudioEnhancementSettings,
    loudness_norm: bool,
    skip_silence: bool,
) -> String {
    let mut parts = Vec::new();
    let bass_db = if audio.bass_boost_db.is_finite() {
        audio.bass_boost_db.clamp(0.0, 12.0)
    } else {
        0.0
    };
    if audio.boost_enabled && bass_db > 0.05 {
        parts.push(format!("lavfi=[lowshelf=f=120:g={bass_db:.1}]"));
    }
    if loudness_norm {
        parts.push("dynaudnorm".to_owned());
    }
    if skip_silence {
        parts.push(
            "lavfi=[silenceremove=stop_periods=-1:stop_duration=0.4:stop_threshold=-42dB]"
                .to_owned(),
        );
    }
    if audio.boost_enabled && audio.compressor_limiter {
        parts.push("lavfi=[alimiter=limit=0.95]".to_owned());
    }
    parts.join(",")
}

/// Builds the comma-separated `libmpv` `af` audio filter chain combining low-shelf bass boost,
/// dynamic loudness normalization (`dynaudnorm`), and anti-clipping limiter (`alimiter`).
#[must_use]
pub fn build_mpv_audio_filter_chain(
    audio: &AudioEnhancementSettings,
    loudness_norm: bool,
) -> String {
    build_mpv_audio_filter_chain_full(audio, loudness_norm, false)
}

/// Returns ordered candidate `libmpv` paths across explicit override, `ecclesia_tube_packs`
/// discovery, managed packs, exe folder, system `PATH`, common OS install locations, and bare
/// dynamic linker names.
#[must_use]
pub fn discover_libmpv_candidates(
    explicit: Option<&Path>,
    packs_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };

    if let Some(path) = explicit {
        push_unique(path.to_path_buf());
    }

    let resolved_packs_root = packs_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(PackManager::default_packs_dir);
    if let Some(discovered) = discover_binary_with_override(
        explicit,
        &resolved_packs_root,
        RuntimeBinary::Libmpv,
        BinarySearchPolicy::PackFirstThenSystem,
    ) {
        push_unique(discovered.path);
    }

    for name in LIBMPV_FILENAMES {
        push_unique(resolved_packs_root.join("libmpv").join(name));
        push_unique(resolved_packs_root.join(name));
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        for name in LIBMPV_FILENAMES {
            push_unique(exe_dir.join(name));
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in LIBMPV_FILENAMES {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    push_unique(candidate);
                }
            }
        }
    }

    for dir in common_os_libmpv_dirs() {
        for name in LIBMPV_FILENAMES {
            let candidate = dir.join(name);
            if candidate.is_file() {
                push_unique(candidate);
            }
        }
    }

    // Bare OS loader library names as final fallback.
    for name in LIBMPV_FILENAMES {
        push_unique(PathBuf::from(name));
    }

    candidates
}

#[cfg(target_os = "windows")]
fn common_os_libmpv_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let base = PathBuf::from(pf);
        dirs.push(base.join("mpv"));
        dirs.push(base.join("namida"));
        dirs.push(base.join("ImPlay"));
        dirs.push(base.join("SVP 4").join("mpv64"));
        dirs.push(base.join("SVP 4"));
    }
    if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
        let base = PathBuf::from(pf86);
        dirs.push(base.join("AppFlowy"));
        dirs.push(base.join("mpv"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        dirs.push(
            PathBuf::from(profile)
                .join("scoop")
                .join("apps")
                .join("mpv")
                .join("current"),
        );
    }
    if let Some(pd) = std::env::var_os("ProgramData") {
        let choco = PathBuf::from(pd).join("chocolatey").join("lib").join("mpv");
        dirs.push(choco.join("tools"));
        dirs.push(choco);
    }
    dirs
}

#[cfg(not(target_os = "windows"))]
fn common_os_libmpv_dirs() -> Vec<PathBuf> {
    Vec::new()
}

/// Probes ordered search locations and returns the first loadable `libmpv` path on this system.
#[must_use]
pub fn discover_libmpv_library(
    explicit: Option<&Path>,
    packs_dir: Option<&Path>,
) -> Option<PathBuf> {
    discover_libmpv_candidates(explicit, packs_dir)
        .into_iter()
        .find(|candidate| {
            let has_parent = candidate
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty());
            if has_parent && !candidate.is_file() {
                return false;
            }
            MpvLibrary::load(candidate).is_ok()
        })
}

/// Returns `true` when a compatible `libmpv` dynamic library is installed and loadable on this
/// system (searching `packs_dir`, executable directory, system `PATH`, and common OS locations).
#[must_use]
pub fn is_libmpv_available(packs_dir: Option<&Path>) -> bool {
    discover_libmpv_library(None, packs_dir).is_some()
}

/// Probes whether a dynamic `libmpv` library exists at `candidate` and exposes required symbols.
///
/// # Errors
/// Returns [`PlayerCoordinatorError::LibmpvLoad`] if the shared library cannot be opened or lacks
/// core `libmpv` client symbols.
pub fn probe_libmpv(candidate: &Path) -> Result<PlayerEngineKind, PlayerCoordinatorError> {
    let _lib = MpvLibrary::load(candidate)?;
    Ok(PlayerEngineKind::Libmpv)
}

/// Validates that an external subtitle path uses a supported caption extension.
///
/// # Errors
/// Returns [`PlayerError::InvalidParameter`] if the path is missing or uses an unsupported format.
fn validate_subtitle_extension(path: &Path) -> Result<(), PlayerError> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    if ext
        .as_deref()
        .is_some_and(|e| SUBTITLE_EXTENSIONS.contains(&e))
    {
        Ok(())
    } else {
        Err(PlayerError::InvalidParameter(format!(
            "unsupported subtitle format: {}",
            path.display()
        )))
    }
}

/// Formats `http-header-fields` in libmpv's comma-separated list syntax.
fn format_http_header_fields(headers: &[(String, String)]) -> Option<String> {
    if headers.is_empty() {
        return None;
    }
    let joined = headers
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .map(|(k, v)| format!("{}: {}", k.trim(), v.trim().replace(',', "")))
        .collect::<Vec<_>>()
        .join(",");
    (!joined.is_empty()).then_some(joined)
}

/// Production dynamic `libmpv` playback backend implementing [`PlayerBackend`].
pub struct MpvBackend {
    handle: MpvHandleGuard,
    config: MpvConfig,
    snapshot: PlaybackSnapshot,
    current_manifest: Option<StreamManifest>,
    preserve_pitch: bool,
    loudness_norm: bool,
    base_volume: f32,
    loop_video: bool,
    ab_loop_repeat_count: Option<u32>,
    video_filters: VideoFilterSettings,
    video_transform: VideoTransformSettings,
    audio_enhancement: AudioEnhancementSettings,
    preferred_audio_lang: Option<String>,
    pending_captions_attach: bool,
}

impl std::fmt::Debug for MpvBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MpvBackend")
            .field("library_path", &self.handle.lib.resolved_path)
            .field("snapshot", &self.snapshot)
            .finish()
    }
}

impl MpvBackend {
    /// Discovers, dynamically loads, and initializes a `libmpv` playback instance using `config`.
    ///
    /// # Errors
    /// Returns [`PlayerError::EngineUnavailable`] if no compatible `libmpv` library is found or
    /// initialization fails.
    pub fn new(config: MpvConfig) -> Result<Self, PlayerError> {
        let candidates =
            discover_libmpv_candidates(config.library_path.as_deref(), config.packs_dir.as_deref());
        let mut last_err = String::from("no libmpv library found in packs, exe folder, or PATH");

        for candidate in candidates {
            let has_parent = candidate
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty());
            if has_parent && !candidate.is_file() {
                continue;
            }
            let lib = match MpvLibrary::load(&candidate) {
                Ok(lib) => lib,
                Err(err) => {
                    last_err = err.to_string();
                    continue;
                }
            };

            // SAFETY: `mpv_client_api_version` is a pure read-only C ABI query.
            let api_ver = u64::from(unsafe { (lib.fns.client_api_version)() });
            if api_ver < MPV_API_VERSION_MIN {
                last_err = format!(
                    "libmpv client API version 0x{api_ver:x} is older than required 0x{MPV_API_VERSION_MIN:x}"
                );
                continue;
            }

            // SAFETY: `mpv_create` allocates a new independent client handle or returns null.
            let raw_ptr = unsafe { (lib.fns.create)() };
            let Some(raw) = NonNull::new(raw_ptr) else {
                last_err = "mpv_create returned null handle".to_owned();
                continue;
            };
            let handle = MpvHandleGuard { raw, lib };

            let backend = Self {
                handle,
                preserve_pitch: config.preserve_pitch,
                loudness_norm: config.loudness_normalization,
                config: config.clone(),
                snapshot: PlaybackSnapshot {
                    engine: PlayerEngineKind::Libmpv,
                    ..PlaybackSnapshot::default()
                },
                current_manifest: None,
                base_volume: 1.0,
                loop_video: false,
                ab_loop_repeat_count: None,
                video_filters: VideoFilterSettings::default(),
                video_transform: VideoTransformSettings::default(),
                audio_enhancement: AudioEnhancementSettings::default(),
                preferred_audio_lang: None,
                pending_captions_attach: false,
            };

            if let Err(err) = backend.set_option("vo", &backend.config.video_output) {
                last_err = err.to_string();
                continue;
            }

            // Optional/build-dependent options (script-less DLLs omit `osc`, `ytdl`, etc.):
            // apply best-effort so minimal Windows builds initialize cleanly.
            let optional_opts: &[(&str, &str)] = &[
                ("hwdec", &backend.config.hwdec),
                ("keep-open", "yes"),
                ("idle", "yes"),
                ("terminal", "no"),
                ("osc", "no"),
                ("osd-level", "0"),
                ("hr-seek", "no"),
                ("demuxer-seekable-cache", "yes"),
                ("cache", "yes"),
                ("cache-secs", "120"),
                ("cache-pause-initial", "no"),
                ("cache-pause-wait", "0.25"),
                ("demuxer-readahead-secs", "30"),
                ("demuxer-max-bytes", "96MiB"),
                ("demuxer-max-back-bytes", "32MiB"),
                ("audio-stream-silence", "yes"),
                (
                    "demuxer-lavf-o",
                    "reconnect=1,reconnect_streamed=1,reconnect_delay_max=2,multiple_requests=1",
                ),
                ("sws-scaler", "bilinear"),
                ("vd-lavc-threads", "0"),
                ("ytdl", "no"),
                ("volume-max", "1000"),
                (
                    "audio-pitch-correction",
                    if backend.preserve_pitch { "yes" } else { "no" },
                ),
            ];
            for &(k, v) in optional_opts {
                if let Err(err) = backend.set_option(k, v) {
                    log::debug!("libmpv option `{k}={v}` skipped: {err}");
                }
            }
            let initial_af =
                build_mpv_audio_filter_chain(&backend.audio_enhancement, backend.loudness_norm);
            if !initial_af.is_empty()
                && let Err(err) = backend.set_option("af", &initial_af)
            {
                log::debug!("libmpv option `af` skipped: {err}");
            }
            if let Some(ref proxy) = backend.config.proxy_url
                && let Err(err) = backend.set_option("http-proxy", proxy)
            {
                log::debug!("libmpv option `http-proxy` skipped: {err}");
            }
            if let Some(headers) = format_http_header_fields(&backend.config.http_headers)
                && let Err(err) = backend.set_option("http-header-fields", &headers)
            {
                log::debug!("libmpv option `http-header-fields` skipped: {err}");
            }

            // SAFETY: `backend.handle.raw` is a newly created uninitialized mpv handle.
            let init_rc =
                unsafe { (backend.handle.lib.fns.initialize)(backend.handle.raw.as_ptr()) };
            if init_rc < 0 {
                last_err = format!(
                    "mpv_initialize failed for {} with error code {init_rc}",
                    backend.handle.lib.resolved_path.display()
                );
                continue;
            }

            return Ok(backend);
        }

        Err(PlayerError::EngineUnavailable(last_err))
    }

    /// Returns the filesystem path of the loaded `libmpv` dynamic library.
    #[must_use]
    pub fn library_path(&self) -> &Path {
        &self.handle.lib.resolved_path
    }

    /// Returns the loaded `libmpv` client API version integer.
    #[must_use]
    pub fn client_api_version(&self) -> u64 {
        // SAFETY: Pure read-only version query on the loaded `libmpv` library.
        u64::from(unsafe { (self.handle.lib.fns.client_api_version)() })
    }

    /// Returns the opaque `mpv_handle*` pointer for attaching a platform render context.
    #[must_use]
    pub fn raw_handle(&self) -> *mut c_void {
        self.handle.raw.as_ptr().cast::<c_void>()
    }

    /// Sets audio pitch preservation when playing at speeds other than `1.0x`.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the property update.
    pub fn set_pitch_correction(&mut self, preserve_pitch: bool) -> Result<(), PlayerError> {
        self.set_property_string(
            "audio-pitch-correction",
            if preserve_pitch { "yes" } else { "no" },
        )?;
        self.preserve_pitch = preserve_pitch;
        Ok(())
    }

    /// Enables or disables real-time dynamic audio loudness normalization (`af=dynaudnorm`),
    /// preserving any active bass boost or limiter filters.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the filter update.
    pub fn set_loudness_normalization(&mut self, enabled: bool) -> Result<(), PlayerError> {
        let af = build_mpv_audio_filter_chain(&self.audio_enhancement, enabled);
        self.set_property_string("af", &af)?;
        self.loudness_norm = enabled;
        Ok(())
    }

    /// Enables or disables whole-video looping (`loop-file=inf` / `loop-file=no`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the property update.
    pub fn set_loop_video(&mut self, enabled: bool) -> Result<(), PlayerError> {
        self.set_property_string("loop-file", if enabled { "inf" } else { "no" })?;
        self.loop_video = enabled;
        Ok(())
    }

    /// Returns whether whole-video repeat looping is currently enabled.
    #[must_use]
    pub const fn is_loop_video(&self) -> bool {
        self.loop_video
    }

    /// Returns the active finite A-B loop repeat count (`None` = infinite or no A-B loop).
    #[must_use]
    pub const fn ab_loop_repeat_count(&self) -> Option<u32> {
        self.ab_loop_repeat_count
    }

    /// Returns the currently applied real-time video filter configuration.
    #[must_use]
    pub fn video_filters(&self) -> &VideoFilterSettings {
        &self.video_filters
    }

    /// Returns the currently applied video flip and rotation transform configuration.
    #[must_use]
    pub const fn video_transform(&self) -> VideoTransformSettings {
        self.video_transform
    }

    /// Returns the currently applied audio boost, bass boost, and limiter configuration.
    #[must_use]
    pub const fn audio_enhancement(&self) -> AudioEnhancementSettings {
        self.audio_enhancement
    }

    /// Configures an inclusive A-B repeat loop with an optional finite repeat count (`None` =
    /// infinite repetitions).
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if `end <= start` or [`PlayerError::Internal`]
    /// if `libmpv` rejects the property update.
    pub fn set_ab_loop_with_repeats(
        &mut self,
        range: Option<AbLoopRange>,
        repeat_count: Option<u32>,
    ) -> Result<(), PlayerError> {
        match range {
            Some(loop_range) => {
                if loop_range.end <= loop_range.start {
                    return Err(PlayerError::InvalidParameter(
                        "A-B loop end must be strictly greater than start".to_owned(),
                    ));
                }
                self.set_property_f64("ab-loop-a", loop_range.start.as_secs_f64())?;
                self.set_property_f64("ab-loop-b", loop_range.end.as_secs_f64())?;
                let count_val = match repeat_count {
                    Some(n) if n > 0 => n.to_string(),
                    _ => "inf".to_owned(),
                };
                self.set_property_string("ab-loop-count", &count_val)?;
                self.snapshot.ab_loop = Some(loop_range);
                self.ab_loop_repeat_count = repeat_count.filter(|&n| n > 0);
                Ok(())
            }
            None => {
                self.set_property_string("ab-loop-a", "no")?;
                self.set_property_string("ab-loop-b", "no")?;
                self.set_property_string("ab-loop-count", "inf")?;
                self.snapshot.ab_loop = None;
                self.ab_loop_repeat_count = None;
                Ok(())
            }
        }
    }

    /// Applies real-time color and tone filters (`brightness`, `contrast`, `saturation`, `hue`,
    /// and `vf` blur/grayscale/sepia/invert) to the `libmpv` video pipeline.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects any property update.
    pub fn set_video_filters(&mut self, filters: &VideoFilterSettings) -> Result<(), PlayerError> {
        if filters.enabled {
            self.set_property_i64(
                "brightness",
                map_filter_multiplier_to_mpv(filters.brightness),
            )?;
            self.set_property_i64("contrast", map_filter_multiplier_to_mpv(filters.contrast))?;
            self.set_property_i64(
                "saturation",
                map_filter_multiplier_to_mpv(filters.saturation),
            )?;
            self.set_property_i64("hue", map_hue_deg_to_mpv(filters.hue_deg))?;
        } else {
            self.set_property_i64("brightness", 0)?;
            self.set_property_i64("contrast", 0)?;
            self.set_property_i64("saturation", 0)?;
            self.set_property_i64("hue", 0)?;
        }
        let vf = build_mpv_video_filter_chain(filters, &self.video_transform);
        self.set_property_string("vf", &vf)?;
        self.video_filters = filters.clone();
        Ok(())
    }

    /// Applies horizontal flip (`vf=hflip`) and 90-degree clockwise video rotation
    /// (`video-rotate=0|90|180|270`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects any property update.
    pub fn set_video_transform(
        &mut self,
        transform: &VideoTransformSettings,
    ) -> Result<(), PlayerError> {
        let deg_str = transform.rotation.degrees().to_string();
        self.set_property_string("video-rotate", &deg_str)?;
        let vf = build_mpv_video_filter_chain(&self.video_filters, transform);
        self.set_property_string("vf", &vf)?;
        self.video_transform = *transform;
        Ok(())
    }

    /// Applies volume boost (`1.0x..=10.0x`), low-shelf bass boost (`0..=12 dB`), and limiter
    /// settings to the running `libmpv` audio pipeline.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the filter or volume update.
    pub fn set_audio_enhancement(
        &mut self,
        audio: &AudioEnhancementSettings,
    ) -> Result<(), PlayerError> {
        let af = build_mpv_audio_filter_chain(audio, self.loudness_norm);
        self.set_property_string("af", &af)?;

        let boost = if audio.boost_enabled && audio.volume_boost.is_finite() {
            audio.volume_boost.clamp(MIN_VOLUME_BOOST, MAX_VOLUME_BOOST)
        } else {
            1.0
        };
        let effective = (self.base_volume * boost).clamp(0.0, MAX_VOLUME_BOOST);
        self.set_property_f64("volume", f64::from(effective) * 100.0)?;
        self.audio_enhancement = *audio;
        self.snapshot.volume = effective;
        Ok(())
    }

    /// Updates adaptive codec preference and high-framerate limiting for subsequent stream loads.
    pub fn set_stream_preferences(
        &mut self,
        preferred_codec: VideoCodecPreference,
        disable_high_framerate: bool,
    ) {
        self.config.preferred_codec = preferred_codec;
        self.config.disable_high_framerate = disable_high_framerate;
    }

    /// Updates hardware decoding mode (for example `"auto-copy"`, `"d3d11va-copy"`, or `"no"`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the option.
    pub fn set_hardware_decode(&mut self, mode: &str) -> Result<(), PlayerError> {
        self.set_property_string("hwdec", mode)?;
        self.config.hwdec = mode.to_owned();
        Ok(())
    }

    /// Switches active audio track by mpv track ID (`"auto"`, `"no"`, or numeric track id).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the track selection.
    pub fn select_audio_track(&mut self, track_id: &str) -> Result<(), PlayerError> {
        self.set_property_string("aid", track_id)
    }

    /// Sets the preferred BCP-47 audio language used when selecting adaptive audio streams.
    pub fn set_preferred_audio_language(&mut self, language: Option<String>) {
        self.preferred_audio_lang = language;
    }

    /// Loads and selects an external subtitle file (`.srt`, `.vtt`, `.ass`, `.ssa`, `.sub`).
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if the path is invalid or unsupported, or
    /// [`PlayerError::Internal`] if `libmpv` fails to load the track.
    pub fn add_external_subtitle(&mut self, path: &Path) -> Result<(), PlayerError> {
        validate_subtitle_extension(path)?;
        let Some(path_str) = path.to_str() else {
            return Err(PlayerError::InvalidParameter(
                "subtitle path must be valid UTF-8".to_owned(),
            ));
        };
        self.run_command(&["sub-add", path_str, "select"])
    }

    /// Captures the current video frame (including rendered subtitles) to `output_path`.
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] or [`PlayerError::Internal`] on failure.
    pub fn screenshot_to_file(&self, output_path: &Path) -> Result<(), PlayerError> {
        let Some(path_str) = output_path.to_str() else {
            return Err(PlayerError::InvalidParameter(
                "screenshot output path must be valid UTF-8".to_owned(),
            ));
        };
        self.run_command(&["screenshot-to-file", path_str, "subtitles"])
    }

    /// Drains queued `libmpv` events without blocking past `timeout_secs` and refreshes cached state.
    pub fn poll_events(&mut self, timeout_secs: f64) -> Vec<MpvPlayerEvent> {
        let mut events = Vec::new();
        let mut first_timeout = if timeout_secs.is_finite() && timeout_secs >= 0.0 {
            timeout_secs
        } else {
            0.0
        };

        for _ in 0..64 {
            // SAFETY: `self.handle.raw` is a live initialized `mpv_handle`.
            let ev_ptr = unsafe {
                (self.handle.lib.fns.wait_event)(self.handle.raw.as_ptr(), first_timeout)
            };
            first_timeout = 0.0;
            if ev_ptr.is_null() {
                break;
            }
            // SAFETY: `mpv_wait_event` returns a pointer valid until the next `mpv_wait_event` call.
            let ev_id = unsafe { (*ev_ptr).event_id };
            match ev_id {
                MPV_EVENT_NONE => break,
                MPV_EVENT_SHUTDOWN => {
                    self.snapshot.state = PlaybackState::Idle;
                    events.push(MpvPlayerEvent::Shutdown);
                    break;
                }
                MPV_EVENT_START_FILE => {
                    self.snapshot.state = PlaybackState::Buffering;
                    events.push(MpvPlayerEvent::StartFile);
                }
                MPV_EVENT_FILE_LOADED => {
                    if self.pending_captions_attach {
                        self.pending_captions_attach = false;
                        if let Some(manifest) = &self.current_manifest {
                            for caption in &manifest.captions {
                                let _ = self.run_command(&[
                                    "sub-add",
                                    &caption.url,
                                    "auto",
                                    &caption.label,
                                ]);
                            }
                        }
                    }
                    self.refresh_timeline_snapshot();
                    events.push(MpvPlayerEvent::FileLoaded);
                }
                MPV_EVENT_END_FILE => {
                    self.snapshot.state = PlaybackState::Ended;
                    events.push(MpvPlayerEvent::EndFile);
                }
                MPV_EVENT_SEEK => {
                    events.push(MpvPlayerEvent::Seek);
                }
                MPV_EVENT_PLAYBACK_RESTART => {
                    self.refresh_timeline_snapshot();
                    events.push(MpvPlayerEvent::PlaybackRestart);
                }
                MPV_EVENT_PROPERTY_CHANGE => {
                    self.refresh_timeline_snapshot();
                    events.push(MpvPlayerEvent::PropertyChange);
                }
                _ => {}
            }
        }
        events
    }

    /// Queries full Stats for Nerds telemetry directly from the running `libmpv` instance.
    #[must_use]
    pub fn telemetry(&self) -> PlayerTelemetry {
        let width = self
            .get_property_i64("width")
            .and_then(|v| u32::try_from(v).ok());
        let height = self
            .get_property_i64("height")
            .and_then(|v| u32::try_from(v).ok());
        let resolution = width.zip(height);

        let audio_tracks = self
            .current_manifest
            .as_ref()
            .map(|m| {
                m.audio_streams
                    .iter()
                    .enumerate()
                    .map(|(idx, a)| AudioTrack {
                        id: (idx + 1).to_string(),
                        label: a
                            .track_name
                            .clone()
                            .or_else(|| a.language.clone())
                            .unwrap_or_else(|| format!("Audio {}", idx + 1)),
                        language: a.language.clone(),
                        is_original: idx == 0,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let caption_tracks = self
            .current_manifest
            .as_ref()
            .map(|m| m.captions.clone())
            .unwrap_or_default();

        PlayerTelemetry {
            engine: PlayerEngineKind::Libmpv,
            video_id: self
                .snapshot
                .video_id
                .as_ref()
                .map(|id| id.as_str().to_owned()),
            video_codec: self.get_property_string("video-codec"),
            audio_codec: self.get_property_string("audio-codec-name"),
            resolution,
            fps_container: self.get_property_f64("container-fps"),
            fps_estimated: self.get_property_f64("estimated-vf-fps"),
            video_bitrate_bps: self
                .get_property_f64("video-bitrate")
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v as u64),
            audio_bitrate_bps: self
                .get_property_f64("audio-bitrate")
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v as u64),
            dropped_frames: self
                .get_property_i64("frame-drop-count")
                .and_then(|v| u64::try_from(v).ok())
                .unwrap_or(0),
            hwdec_active: self.get_property_string("hwdec-current"),
            audio_sample_rate_hz: self
                .get_property_i64("audio-params/samplerate")
                .and_then(|v| u32::try_from(v).ok()),
            audio_channels: self
                .get_property_i64("audio-params/channel-count")
                .and_then(|v| u32::try_from(v).ok()),
            cache_duration_secs: self.get_property_f64("demuxer-cache-duration"),
            playback_rate: self.snapshot.playback_rate,
            volume: self.snapshot.volume,
            loudness_norm_active: self.loudness_norm,
            pitch_correction_active: self.preserve_pitch,
            audio_tracks,
            caption_tracks,
        }
    }

    fn refresh_timeline_snapshot(&mut self) {
        if let Some(pos) = self.get_property_f64("time-pos")
            && pos.is_finite()
            && pos >= 0.0
        {
            self.snapshot.position_secs = pos;
        }
        if let Some(dur) = self.get_property_f64("duration")
            && dur.is_finite()
            && dur > 0.0
        {
            self.snapshot.duration_secs = Some(dur);
        }
        if let Some(cache) = self.get_property_f64("demuxer-cache-duration")
            && cache.is_finite()
            && cache >= 0.0
        {
            self.snapshot.buffered_secs = self.snapshot.position_secs + cache;
        }
        if let Some(paused) = self.get_property_flag("pause") {
            self.snapshot.state = if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            };
        }
    }

    fn set_option(&self, name: &str, value: &str) -> Result<(), PlayerError> {
        let name_c = to_cstring(name)?;
        let val_c = to_cstring(value)?;
        // SAFETY: `self.handle.raw` is a live handle; `name_c` and `val_c` are NUL-terminated.
        let rc = unsafe {
            (self.handle.lib.fns.set_option_string)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                val_c.as_ptr(),
            )
        };
        check_mpv_rc(rc, name)
    }

    fn set_property_string(&self, name: &str, value: &str) -> Result<(), PlayerError> {
        let name_c = to_cstring(name)?;
        let val_c = to_cstring(value)?;
        // SAFETY: `self.handle.raw` is live; both C strings are valid for the call duration.
        let rc = unsafe {
            (self.handle.lib.fns.set_property_string)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                val_c.as_ptr(),
            )
        };
        check_mpv_rc(rc, name)
    }

    fn set_property_flag(&self, name: &str, value: bool) -> Result<(), PlayerError> {
        let name_c = to_cstring(name)?;
        let mut flag: c_int = i32::from(value);
        // SAFETY: `flag` points to a valid stack `c_int` matching `MPV_FORMAT_FLAG`.
        let rc = unsafe {
            (self.handle.lib.fns.set_property)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                MPV_FORMAT_FLAG,
                (&raw mut flag).cast::<c_void>(),
            )
        };
        check_mpv_rc(rc, name)
    }

    fn set_property_i64(&self, name: &str, mut value: i64) -> Result<(), PlayerError> {
        let name_c = to_cstring(name)?;
        // SAFETY: `value` points to a valid stack `i64` matching `MPV_FORMAT_INT64`.
        let rc = unsafe {
            (self.handle.lib.fns.set_property)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                MPV_FORMAT_INT64,
                (&raw mut value).cast::<c_void>(),
            )
        };
        check_mpv_rc(rc, name)
    }

    fn set_property_f64(&self, name: &str, mut value: f64) -> Result<(), PlayerError> {
        let name_c = to_cstring(name)?;
        // SAFETY: `value` points to a valid stack `f64` matching `MPV_FORMAT_DOUBLE`.
        let rc = unsafe {
            (self.handle.lib.fns.set_property)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut value).cast::<c_void>(),
            )
        };
        check_mpv_rc(rc, name)
    }

    fn get_property_string(&self, name: &str) -> Option<String> {
        let name_c = CString::new(name).ok()?;
        // SAFETY: Returns an mpv-owned C string or null; freed with `mpv_free` below.
        let ptr = unsafe {
            (self.handle.lib.fns.get_property_string)(self.handle.raw.as_ptr(), name_c.as_ptr())
        };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr` is a non-null NUL-terminated string allocated by libmpv.
        let result = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        // SAFETY: `ptr` was allocated by `mpv_get_property_string` and must be freed via `mpv_free`.
        unsafe {
            (self.handle.lib.fns.free)(ptr.cast::<c_void>());
        }
        Some(result)
    }

    fn get_property_f64(&self, name: &str) -> Option<f64> {
        let name_c = CString::new(name).ok()?;
        let mut out: c_double = 0.0;
        // SAFETY: `out` is a valid stack `c_double` matching `MPV_FORMAT_DOUBLE`.
        let rc = unsafe {
            (self.handle.lib.fns.get_property)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut out).cast::<c_void>(),
            )
        };
        (rc >= 0).then_some(out)
    }

    fn get_property_i64(&self, name: &str) -> Option<i64> {
        let name_c = CString::new(name).ok()?;
        let mut out: i64 = 0;
        // SAFETY: `out` is a valid stack `i64` matching `MPV_FORMAT_INT64`.
        let rc = unsafe {
            (self.handle.lib.fns.get_property)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                MPV_FORMAT_INT64,
                (&raw mut out).cast::<c_void>(),
            )
        };
        (rc >= 0).then_some(out)
    }

    fn get_property_flag(&self, name: &str) -> Option<bool> {
        let name_c = CString::new(name).ok()?;
        let mut out: c_int = 0;
        // SAFETY: `out` is a valid stack `c_int` matching `MPV_FORMAT_FLAG`.
        let rc = unsafe {
            (self.handle.lib.fns.get_property)(
                self.handle.raw.as_ptr(),
                name_c.as_ptr(),
                MPV_FORMAT_FLAG,
                (&raw mut out).cast::<c_void>(),
            )
        };
        (rc >= 0).then_some(out != 0)
    }

    fn run_command(&self, args: &[&str]) -> Result<(), PlayerError> {
        let cstrings: Result<Vec<CString>, PlayerError> =
            args.iter().map(|a| to_cstring(a)).collect();
        let cstrings = cstrings?;
        let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: `ptrs` is a NULL-terminated array of valid C string pointers owned by `cstrings`.
        let rc = unsafe { (self.handle.lib.fns.command)(self.handle.raw.as_ptr(), ptrs.as_ptr()) };
        check_mpv_rc(rc, args.first().copied().unwrap_or("command"))
    }
}

impl PlayerBackend for MpvBackend {
    fn engine_kind(&self) -> PlayerEngineKind {
        PlayerEngineKind::Libmpv
    }

    fn capabilities(&self) -> PlayerCapabilities {
        PlayerCapabilities {
            hardware_decode: true,
            loudness_normalization: true,
            frame_stepping: true,
            ab_loop: true,
            audio_device_selection: true,
        }
    }

    fn snapshot(&self) -> PlaybackSnapshot {
        let mut snap = self.snapshot.clone();
        if let Some(pos) = self.get_property_f64("time-pos")
            && pos.is_finite()
            && pos >= 0.0
        {
            snap.position_secs = pos;
        }
        if let Some(dur) = self.get_property_f64("duration")
            && dur.is_finite()
            && dur > 0.0
        {
            snap.duration_secs = Some(dur);
        }
        if let Some(cache) = self.get_property_f64("demuxer-cache-duration")
            && cache.is_finite()
            && cache >= 0.0
        {
            snap.buffered_secs = snap.position_secs + cache;
        }
        snap
    }

    fn load(
        &mut self,
        manifest: &StreamManifest,
        start_offset: Duration,
    ) -> Result<(), PlayerError> {
        let selected = select_media_streams_with_prefs(
            manifest,
            self.snapshot.active_quality,
            self.config.format_mode,
            self.preferred_audio_lang.as_deref(),
            self.config.preferred_codec,
            self.config.disable_high_framerate,
        )
        .ok_or_else(|| {
            PlayerError::LoadFailed(format!(
                "manifest for {} contains no playable streams",
                manifest.video_id
            ))
        })?;

        if let Some(ref ua) = manifest.stream_user_agent {
            let _ = self.set_property_string("user-agent", ua);
        }

        if start_offset > Duration::ZERO {
            let start_str = format!("{:.3}", start_offset.as_secs_f64());
            self.set_property_string("start", &start_str)?;
        } else {
            let _ = self.set_property_string("start", "none");
        }

        if let Some(audio_url) = selected.separate_audio_url {
            self.run_command(&["change-list", "audio-files", "set", audio_url])?;
        } else {
            let _ = self.run_command(&["change-list", "audio-files", "clr", ""]);
        }
        let _ = self.run_command(&["change-list", "sub-files", "clr", ""]);

        self.run_command(&["loadfile", selected.primary_url, "replace"])?;

        self.pending_captions_attach = !manifest.captions.is_empty();
        self.current_manifest = Some(manifest.clone());
        self.snapshot.video_id = Some(manifest.video_id.clone());
        self.snapshot.position_secs = start_offset.as_secs_f64();
        self.snapshot.state = PlaybackState::Buffering;
        Ok(())
    }

    fn play(&mut self) -> Result<(), PlayerError> {
        self.set_property_flag("pause", false)?;
        self.snapshot.state = PlaybackState::Playing;
        Ok(())
    }

    fn pause(&mut self) -> Result<(), PlayerError> {
        self.set_property_flag("pause", true)?;
        self.snapshot.state = PlaybackState::Paused;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), PlayerError> {
        self.run_command(&["stop"])?;
        self.snapshot.state = PlaybackState::Idle;
        self.snapshot.position_secs = 0.0;
        self.snapshot.buffered_secs = 0.0;
        Ok(())
    }

    fn seek(&mut self, position: Duration) -> Result<(), PlayerError> {
        let target = format!("{:.3}", position.as_secs_f64());
        self.run_command(&["seek", &target, "absolute+keyframes"])?;
        self.snapshot.position_secs = position.as_secs_f64();
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), PlayerError> {
        if !volume.is_finite() || volume < 0.0 {
            return Err(PlayerError::InvalidParameter(format!(
                "volume must be finite and non-negative, got {volume}"
            )));
        }
        let effective = if volume <= 1.0 {
            self.base_volume = volume;
            let boost = if self.audio_enhancement.boost_enabled
                && self.audio_enhancement.volume_boost.is_finite()
            {
                self.audio_enhancement
                    .volume_boost
                    .clamp(MIN_VOLUME_BOOST, MAX_VOLUME_BOOST)
            } else {
                1.0
            };
            (volume * boost).clamp(0.0, MAX_VOLUME_BOOST)
        } else {
            self.base_volume = 1.0;
            volume.clamp(0.0, MAX_VOLUME_BOOST)
        };
        self.set_property_f64("volume", f64::from(effective) * 100.0)?;
        self.snapshot.volume = effective;
        Ok(())
    }

    fn set_mute(&mut self, mode: MuteMode) -> Result<(), PlayerError> {
        self.set_property_flag("mute", matches!(mode, MuteMode::Muted))?;
        self.snapshot.mute = mode;
        Ok(())
    }

    fn set_playback_rate(&mut self, rate: f32) -> Result<(), PlayerError> {
        if !rate.is_finite() || !(MIN_PLAYBACK_RATE..=MAX_PLAYBACK_RATE).contains(&rate) {
            return Err(PlayerError::InvalidParameter(format!(
                "playback rate must be within {MIN_PLAYBACK_RATE}..={MAX_PLAYBACK_RATE}, got {rate}"
            )));
        }
        self.set_property_f64("speed", f64::from(rate))?;
        self.snapshot.playback_rate = rate;
        Ok(())
    }

    fn select_quality(&mut self, quality: MediaQuality) -> Result<(), PlayerError> {
        self.snapshot.active_quality = quality;
        if let Some(manifest) = self.current_manifest.clone() {
            let current_pos = Duration::from_secs_f64(self.snapshot.position_secs.max(0.0));
            self.load(&manifest, current_pos)?;
        }
        Ok(())
    }

    fn select_caption(&mut self, language_code: Option<&str>) -> Result<(), PlayerError> {
        let Some(code) = language_code else {
            return self.set_property_string("sid", "no");
        };
        if let Some(manifest) = &self.current_manifest
            && let Some(idx) = manifest
                .captions
                .iter()
                .position(|c| c.language_code.eq_ignore_ascii_case(code))
        {
            return self.set_property_string("sid", &(idx + 1).to_string());
        }
        self.set_property_string("slang", code)?;
        self.set_property_string("sid", "auto")
    }

    fn set_ab_loop(&mut self, range: Option<AbLoopRange>) -> Result<(), PlayerError> {
        self.set_ab_loop_with_repeats(range, None)
    }
}

pub(crate) fn to_cstring(s: &str) -> Result<CString, PlayerError> {
    CString::new(s).map_err(|_| {
        PlayerError::InvalidParameter("mpv string argument must not contain NUL bytes".to_owned())
    })
}

pub(crate) fn check_mpv_rc(rc: c_int, op: &str) -> Result<(), PlayerError> {
    if rc >= 0 {
        Ok(())
    } else {
        Err(PlayerError::Internal(format!(
            "libmpv `{op}` failed with error code {rc}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use ecclesia_tube_core::{VideoFilterPreset, VideoRotation};

    use super::*;

    #[test]
    fn discovers_explicit_packs_and_system_candidates_in_priority_order() {
        let explicit = Path::new("custom/libmpv-2.dll");
        let packs = Path::new("user/packs");
        let list = discover_libmpv_candidates(Some(explicit), Some(packs));
        assert!(!list.is_empty());
        assert_eq!(list[0], explicit);
        assert!(list.iter().any(|p| p.starts_with(packs.join("libmpv"))));
        assert!(list.iter().any(|p| p == Path::new(LIBMPV_FILENAMES[0])));
    }

    #[test]
    fn validates_subtitle_extensions_and_header_formatting() {
        assert!(validate_subtitle_extension(Path::new("captions.vtt")).is_ok());
        assert!(validate_subtitle_extension(Path::new("captions.SRT")).is_ok());
        assert!(validate_subtitle_extension(Path::new("notes.txt")).is_err());

        let headers = vec![
            ("User-Agent".to_owned(), "EcclesiaTube/0.1".to_owned()),
            ("Referer".to_owned(), "https://example.invalid".to_owned()),
        ];
        assert_eq!(
            format_http_header_fields(&headers).as_deref(),
            Some("User-Agent: EcclesiaTube/0.1,Referer: https://example.invalid")
        );
    }

    #[test]
    fn builds_mpv_video_and_audio_enhancement_filter_chains() {
        assert_eq!(map_filter_multiplier_to_mpv(1.0), 0);
        assert_eq!(map_filter_multiplier_to_mpv(1.5), 50);
        assert_eq!(map_filter_multiplier_to_mpv(0.0), -100);
        assert_eq!(map_filter_multiplier_to_mpv(2.5), 100);
        assert_eq!(map_hue_deg_to_mpv(0.0), 0);
        assert_eq!(map_hue_deg_to_mpv(90.0), 50);
        assert_eq!(map_hue_deg_to_mpv(-180.0), -100);

        let filters = VideoFilterSettings {
            enabled: true,
            preset: VideoFilterPreset::Custom,
            blur_px: 2.5,
            grayscale: 0.5,
            sepia: 0.25,
            invert: 1.0,
            ..VideoFilterSettings::default()
        };
        let transform = VideoTransformSettings {
            flip_horizontal: true,
            flip_vertical: true,
            rotation: VideoRotation::Deg90,
        };
        let vf = build_mpv_video_filter_chain(&filters, &transform);
        assert!(vf.contains("hflip"));
        assert!(vf.contains("vflip"));
        assert!(vf.contains("gblur=sigma=2.50"));
        assert!(vf.contains("hue=s=0.500"));
        assert!(vf.contains("colorchannelmixer="));
        assert!(vf.contains("negate"));

        let audio = AudioEnhancementSettings {
            boost_enabled: true,
            volume_boost: 3.5,
            bass_boost_db: 6.0,
            compressor_limiter: true,
        };
        let af = build_mpv_audio_filter_chain(&audio, true);
        assert_eq!(
            af,
            "lavfi=[lowshelf=f=120:g=6.0],dynaudnorm,lavfi=[alimiter=limit=0.95]"
        );

        let af_idle = build_mpv_audio_filter_chain(&AudioEnhancementSettings::default(), false);
        assert!(af_idle.is_empty());
    }

    #[test]
    fn probing_nonexistent_library_returns_structured_error() {
        let err = probe_libmpv(Path::new("definitely-missing-libmpv-9999.dll"));
        assert!(matches!(
            err,
            Err(PlayerCoordinatorError::LibmpvLoad { .. })
        ));
    }
}
