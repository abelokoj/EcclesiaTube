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
    AUDIO_EQ_BAND_FREQS_HZ, AbLoopRange, AudioEnhancementSettings, AudioEqualizerSettings,
    AudioTrack, CaptionTrack, MediaQuality, MuteMode, PlaybackSnapshot, PlaybackState,
    PlayerBackend, PlayerCapabilities, PlayerEngineKind, PlayerError, StreamFormatMode,
    StreamManifest, SubtitleStyleSettings, VideoCodecPreference, VideoFilterSettings,
    VideoQualityShaderSettings, VideoTransformSettings, VideoUpscalePreset,
};
use ecclesia_tube_packs::{
    BinarySearchPolicy, PackManager, RuntimeBinary, discover_binary_with_override,
};
use libloading::Library;
use serde::Deserialize;

use crate::PlayerCoordinatorError;
use crate::telemetry::{
    PlayerTelemetry, bcp47_language_match_rank, select_media_streams_with_prefs,
};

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

/// Builds the comma-separated `libmpv` `vf` video filter chain combining geometric transforms
/// (`hflip`, `vflip`), real-time color/tone filters (blur, grayscale, sepia, invert), and
/// upscaling, sharpening, or debanding shader filters.
#[must_use]
pub fn build_mpv_video_filter_chain_with_shaders(
    filters: &VideoFilterSettings,
    transform: VideoTransformSettings,
    shaders: &VideoQualityShaderSettings,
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

    let sharpen = if shaders.sharpen_amount.is_finite() {
        shaders.sharpen_amount.clamp(0.0, 1.0)
    } else {
        0.0
    };
    match shaders.upscale_preset {
        VideoUpscalePreset::Off => {
            if sharpen >= 0.05 {
                parts.push(format!("lavfi=[cas=strength={sharpen:.2}]"));
            }
        }
        VideoUpscalePreset::CrispSharpen => {
            let strength = (0.35 + sharpen * 0.45).clamp(0.0, 1.0);
            parts.push(format!("lavfi=[cas=strength={strength:.2}]"));
        }
        VideoUpscalePreset::CinemaCas => {
            let strength = (0.50 + sharpen * 0.40).clamp(0.0, 1.0);
            parts.push(format!("lavfi=[cas=strength={strength:.2}]"));
        }
        VideoUpscalePreset::DebandSmooth => {
            parts.push("lavfi=[gradfun=strength=1.2:radius=16]".to_owned());
            if sharpen >= 0.05 {
                parts.push(format!("lavfi=[cas=strength={sharpen:.2}]"));
            }
        }
        VideoUpscalePreset::AnimeDetail => {
            parts.push("lavfi=[unsharp=5:5:0.85:5:5:0.0]".to_owned());
        }
    }

    parts.join(",")
}

/// Builds the comma-separated `libmpv` `vf` video filter chain for active transform and shader
/// effects (`hflip`, Gaussian blur, grayscale blend, sepia matrix, color invert).
#[must_use]
pub fn build_mpv_video_filter_chain(
    filters: &VideoFilterSettings,
    transform: &VideoTransformSettings,
) -> String {
    build_mpv_video_filter_chain_with_shaders(
        filters,
        *transform,
        &VideoQualityShaderSettings::default(),
    )
}

/// Builds the comma-separated `libmpv` `af` audio filter chain combining low-shelf bass boost,
/// 10-band parametric equalizer, stereo-to-mono downmix, dynamic loudness normalization
/// (`dynaudnorm`), optional silence removal (`silenceremove`), and anti-clipping limiter
/// (`alimiter`).
#[must_use]
pub fn build_mpv_audio_filter_chain_with_eq(
    audio: AudioEnhancementSettings,
    equalizer: &AudioEqualizerSettings,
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
    if equalizer.enabled {
        for (&freq_hz, &raw_db) in AUDIO_EQ_BAND_FREQS_HZ.iter().zip(&equalizer.bands_db) {
            if !raw_db.is_finite() {
                continue;
            }
            let db = raw_db.clamp(-12.0, 12.0);
            if db.abs() >= 0.05 {
                parts.push(format!("lavfi=[equalizer=f={freq_hz}:t=q:w=1.4:g={db:.1}]"));
            }
        }
    }
    if equalizer.mono_downmix {
        parts.push("lavfi=[pan=mono|c0=0.5*c0+0.5*c1]".to_owned());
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
/// dynamic loudness normalization (`dynaudnorm`), anti-clipping limiter (`alimiter`), and
/// optional silence removal (`silenceremove`).
#[must_use]
pub fn build_mpv_audio_filter_chain_full(
    audio: &AudioEnhancementSettings,
    loudness_norm: bool,
    skip_silence: bool,
) -> String {
    build_mpv_audio_filter_chain_with_eq(
        *audio,
        &AudioEqualizerSettings::default(),
        loudness_norm,
        skip_silence,
    )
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
pub(crate) fn validate_subtitle_extension(path: &Path) -> Result<(), PlayerError> {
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

/// Joins non-empty custom `.glsl` shader paths with the platform-native `libmpv` list separator
/// (`;` on Windows, `:` on Unix). Returns an empty string when no shaders are configured.
pub(crate) fn format_glsl_shaders_list(shaders: &[String]) -> String {
    const SEP: &str = if cfg!(windows) { ";" } else { ":" };
    shaders
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .collect::<Vec<_>>()
        .join(SEP)
}

/// Default fallback font family passed to `libmpv` `sub-font` when no custom font is chosen.
///
/// Uses `"Segoe UI"` on Windows so DirectWrite resolves a crisp system UI sans font immediately
/// without relying on Fontconfig generic aliases.
#[must_use]
pub const fn default_mpv_subtitle_font() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Segoe UI"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "sans-serif"
    }
}

/// Normalizes remote subtitle URLs before handing them to `libmpv` `sub-add`.
///
/// YouTube `/api/timedtext` endpoints return proprietary `srv1` XML by default unless a `fmt=`
/// query parameter is present, which FFmpeg inside `libmpv` cannot decode. Appending `fmt=vtt`
/// requests standard WebVTT that `libmpv` and `libass` render natively with full Subtitle Studio
/// styling.
#[must_use]
pub fn normalize_mpv_subtitle_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let is_http = lower.starts_with("http://") || lower.starts_with("https://");
    let is_yt_timedtext = is_http && lower.contains("/api/timedtext");
    if !is_yt_timedtext {
        return trimmed.to_owned();
    }
    let has_fmt = lower.contains("?fmt=") || lower.contains("&fmt=");
    if has_fmt {
        return trimmed.to_owned();
    }
    if trimmed.contains('?') {
        format!("{trimmed}&fmt=vtt")
    } else {
        format!("{trimmed}?fmt=vtt")
    }
}

/// Converts a `#RRGGBB` hex color and `0..=100` opacity percentage into `libmpv`'s `#AARRGGBB`
/// format (`FF` = opaque, `00` = transparent), defaulting safely to `FFFFFF` if the hex color is
/// malformed.
#[must_use]
pub fn format_mpv_argb_hex(hex_rrggbb: &str, opacity_percent: u8) -> String {
    let clamped_pct = u16::from(opacity_percent.min(100));
    let alpha = ((clamped_pct * 255 + 50) / 100) as u8;
    let trimmed = hex_rrggbb.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let rgb = if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        hex.to_ascii_uppercase()
    } else if hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        hex[2..].to_ascii_uppercase()
    } else {
        "FFFFFF".to_owned()
    };
    format!("#{alpha:02X}{rgb}")
}

/// Normalizes a `#RRGGBB` or `#AARRGGBB` hex color string for `libmpv` subtitle properties,
/// falling back to `fallback` when the input is malformed.
pub(crate) fn normalize_mpv_hex_color(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if (hex.len() == 6 || hex.len() == 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("#{}", hex.to_ascii_uppercase())
    } else {
        fallback.to_owned()
    }
}

/// Deserialized `libmpv` `track-list` entry used to resolve primary and secondary subtitle IDs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct MpvTrackEntry {
    #[serde(default)]
    pub(crate) id: i64,
    #[serde(rename = "type", default)]
    pub(crate) track_type: String,
    #[serde(default)]
    pub(crate) lang: Option<String>,
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(rename = "external-filename", default)]
    pub(crate) external_filename: Option<String>,
}

/// Resolves the best matching `libmpv` subtitle track ID (`"1"`, `"2"`, ...) for `language_code`
/// across live `track-list` entries and manifest/sidecar [`CaptionTrack`] metadata.
pub(crate) fn find_matching_sub_track_id(
    tracks: &[MpvTrackEntry],
    captions: &[CaptionTrack],
    language_code: &str,
) -> Option<String> {
    let code = language_code.trim();
    if code.is_empty() {
        return None;
    }
    if let Ok(numeric_id) = code.parse::<u64>()
        && numeric_id > 0
    {
        return Some(numeric_id.to_string());
    }

    let sub_tracks: Vec<&MpvTrackEntry> = tracks
        .iter()
        .filter(|t| t.track_type == "sub" && t.id > 0)
        .collect();

    if let Some(track) = sub_tracks
        .iter()
        .enumerate()
        .filter_map(|(pos, t)| {
            let rank = t
                .lang
                .as_deref()
                .map_or(0, |lang| bcp47_language_match_rank(lang, code));
            (rank > 0).then_some((rank, std::cmp::Reverse(pos), *t))
        })
        .max_by_key(|(rank, rev_pos, _)| (*rank, *rev_pos))
        .map(|(_, _, track)| track)
    {
        return Some(track.id.to_string());
    }

    if let Some(track) = sub_tracks.iter().find(|t| {
        t.title
            .as_deref()
            .is_some_and(|title| title.trim().eq_ignore_ascii_case(code))
    }) {
        return Some(track.id.to_string());
    }

    if let Some((idx, cap)) = captions
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| {
            let rank = bcp47_language_match_rank(&c.language_code, code);
            (rank > 0).then_some((rank, std::cmp::Reverse(idx), idx, c))
        })
        .max_by_key(|(rank, rev_idx, _, _)| (*rank, *rev_idx))
        .map(|(_, _, idx, cap)| (idx, cap))
    {
        if let Some(track) = sub_tracks.iter().find(|t| {
            t.external_filename.as_deref().is_some_and(|f| f == cap.url)
                || t.title
                    .as_deref()
                    .is_some_and(|title| title.eq_ignore_ascii_case(&cap.label))
        }) {
            return Some(track.id.to_string());
        }
        return Some((idx + 1).to_string());
    }

    None
}

/// Identifies the newly added subtitle track ID after invoking `sub-add`.
pub(crate) fn find_newly_added_sub_track_id(
    before_ids: &[i64],
    after_tracks: &[MpvTrackEntry],
    source: &str,
) -> Option<i64> {
    if let Some(track) = after_tracks
        .iter()
        .rev()
        .find(|t| t.track_type == "sub" && t.id > 0 && !before_ids.contains(&t.id))
    {
        return Some(track.id);
    }
    if let Some(track) = after_tracks.iter().rev().find(|t| {
        t.track_type == "sub"
            && t.id > 0
            && t.external_filename.as_deref().is_some_and(|f| f == source)
    }) {
        return Some(track.id);
    }
    after_tracks
        .iter()
        .filter(|t| t.track_type == "sub" && t.id > 0)
        .map(|t| t.id)
        .max()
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
    video_shaders: VideoQualityShaderSettings,
    audio_enhancement: AudioEnhancementSettings,
    equalizer: AudioEqualizerSettings,
    subtitle_style: SubtitleStyleSettings,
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
                video_shaders: VideoQualityShaderSettings::default(),
                audio_enhancement: AudioEnhancementSettings::default(),
                equalizer: AudioEqualizerSettings::default(),
                subtitle_style: SubtitleStyleSettings::default(),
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
                ("video-sync", "audio"),
                ("autosync", "30"),
                ("mc", "0.1"),
                ("initial-audio-sync", "yes"),
                ("hr-seek", "no"),
                ("hr-seek-demuxer-offset", "0.25"),
                ("demuxer-seekable-cache", "yes"),
                ("cache", "yes"),
                ("cache-secs", "120"),
                ("cache-pause-initial", "no"),
                ("cache-pause-wait", "0.25"),
                ("demuxer-readahead-secs", "45"),
                ("demuxer-max-bytes", "256MiB"),
                ("demuxer-max-back-bytes", "64MiB"),
                ("audio-stream-silence", "yes"),
                (
                    "demuxer-lavf-o",
                    "reconnect=1,reconnect_streamed=1,reconnect_delay_max=2,multiple_requests=1",
                ),
                ("sws-scaler", "bilinear"),
                ("vd-lavc-threads", "0"),
                ("vd-lavc-fast", "yes"),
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
            let initial_af = build_mpv_audio_filter_chain_with_eq(
                backend.audio_enhancement,
                &backend.equalizer,
                backend.loudness_norm,
                false,
            );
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
    /// preserving any active bass boost, equalizer, mono downmix, or limiter filters.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the filter update.
    pub fn set_loudness_normalization(&mut self, enabled: bool) -> Result<(), PlayerError> {
        let af = build_mpv_audio_filter_chain_with_eq(
            self.audio_enhancement,
            &self.equalizer,
            enabled,
            false,
        );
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

    /// Returns the currently applied 10-band equalizer and mono downmix configuration.
    #[must_use]
    pub const fn audio_equalizer(&self) -> AudioEqualizerSettings {
        self.equalizer
    }

    /// Returns the currently applied HDR tone-mapping, debanding, and shader configuration.
    #[must_use]
    pub fn video_quality_shaders(&self) -> &VideoQualityShaderSettings {
        &self.video_shaders
    }

    /// Returns the currently applied Subtitle Studio style configuration.
    #[must_use]
    pub fn subtitle_style(&self) -> &SubtitleStyleSettings {
        &self.subtitle_style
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
        let vf = build_mpv_video_filter_chain_with_shaders(
            filters,
            self.video_transform,
            &self.video_shaders,
        );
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
        let vf = build_mpv_video_filter_chain_with_shaders(
            &self.video_filters,
            *transform,
            &self.video_shaders,
        );
        self.set_property_string("vf", &vf)?;
        self.video_transform = *transform;
        Ok(())
    }

    /// Applies HDR tone-mapping, debanding, ICC profile, optional custom GLSL shaders, and
    /// upscaling/sharpening filters without clobbering active color filters or transforms.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the combined `vf` filter chain.
    pub fn set_video_quality_shaders(
        &mut self,
        shaders: &VideoQualityShaderSettings,
    ) -> Result<(), PlayerError> {
        let _ = self.set_property_string("tone-mapping", shaders.hdr_tone_mapping.mpv_value());
        let _ =
            self.set_property_string("deband", if shaders.deband_enabled { "yes" } else { "no" });
        let _ = self.set_property_string(
            "icc-profile-auto",
            if shaders.icc_profile_auto {
                "yes"
            } else {
                "no"
            },
        );
        let glsl = format_glsl_shaders_list(&shaders.custom_glsl_shaders);
        let _ = self.set_property_string("glsl-shaders", &glsl);

        let vf = build_mpv_video_filter_chain_with_shaders(
            &self.video_filters,
            self.video_transform,
            shaders,
        );
        self.set_property_string("vf", &vf)?;
        self.video_shaders = shaders.clone();
        Ok(())
    }

    /// Applies volume boost (`1.0x..=10.0x`), low-shelf bass boost (`0..=12 dB`), and limiter
    /// settings to the running `libmpv` audio pipeline without clobbering equalizer or loudness
    /// filters.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the filter or volume update.
    pub fn set_audio_enhancement(
        &mut self,
        audio: &AudioEnhancementSettings,
    ) -> Result<(), PlayerError> {
        let af = build_mpv_audio_filter_chain_with_eq(
            *audio,
            &self.equalizer,
            self.loudness_norm,
            false,
        );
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

    /// Applies 10-band parametric equalizer and stereo-to-mono downmix settings while composing
    /// with active bass boost, loudness normalization, and limiter filters.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the filter update.
    pub fn set_audio_equalizer(
        &mut self,
        equalizer: &AudioEqualizerSettings,
    ) -> Result<(), PlayerError> {
        let af = build_mpv_audio_filter_chain_with_eq(
            self.audio_enhancement,
            equalizer,
            self.loudness_norm,
            false,
        );
        self.set_property_string("af", &af)?;
        self.equalizer = *equalizer;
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

    /// Selects or disables the simultaneous secondary subtitle track (`secondary-sid`) by BCP-47
    /// language code (`None` or empty clears `secondary-sid`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the property update.
    pub fn select_secondary_caption(&self, language_code: Option<&str>) -> Result<(), PlayerError> {
        let Some(code) = language_code.map(str::trim).filter(|c| !c.is_empty()) else {
            let _ = self.set_property_flag("secondary-sub-visibility", false);
            return self.set_property_string("secondary-sid", "no");
        };
        let _ = self.set_property_flag("secondary-sub-visibility", true);
        let tracks = self.query_tracks();
        let captions = self
            .current_manifest
            .as_ref()
            .map_or(&[][..], |m| m.captions.as_slice());
        if let Some(sid) = find_matching_sub_track_id(&tracks, captions, code) {
            return self.set_property_string("secondary-sid", &sid);
        }
        self.set_property_string("secondary-sid", "auto")
    }

    /// Loads a subtitle URL via `sub-add <url> auto <title>` and selects the newly added track as
    /// `secondary-sid` with `secondary-sub-visibility=yes`.
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if `url` is empty, or [`PlayerError::Internal`]
    /// if `libmpv` rejects the command or property update.
    pub fn load_secondary_subtitle_url(
        &self,
        url: &str,
        title: Option<&str>,
    ) -> Result<(), PlayerError> {
        let trimmed_url = url.trim();
        if trimmed_url.is_empty() {
            return Err(PlayerError::InvalidParameter(
                "secondary subtitle URL must not be empty".to_owned(),
            ));
        }
        let before_ids: Vec<i64> = self
            .query_tracks()
            .into_iter()
            .filter(|t| t.track_type == "sub")
            .map(|t| t.id)
            .collect();
        match title.map(str::trim).filter(|t| !t.is_empty()) {
            Some(label) => self.run_command(&["sub-add", trimmed_url, "auto", label])?,
            None => self.run_command(&["sub-add", trimmed_url, "auto"])?,
        }
        let after_tracks = self.query_tracks();
        let _ = self.set_property_flag("secondary-sub-visibility", true);
        if let Some(new_id) = find_newly_added_sub_track_id(&before_ids, &after_tracks, trimmed_url)
        {
            self.set_property_string("secondary-sid", &new_id.to_string())
        } else {
            self.set_property_string("secondary-sid", "auto")
        }
    }

    /// Validates and loads a local subtitle file on disk as either the primary (`sid`) or
    /// secondary (`secondary-sid`) subtitle track.
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if `path` is missing, unsupported, or non-UTF-8,
    /// or [`PlayerError::Internal`] if `libmpv` fails to load or select the track.
    pub fn add_external_subtitle_file(
        &self,
        path: &Path,
        as_secondary: bool,
    ) -> Result<(), PlayerError> {
        if !path.is_file() {
            return Err(PlayerError::InvalidParameter(format!(
                "subtitle file not found: {}",
                path.display()
            )));
        }
        validate_subtitle_extension(path)?;
        let Some(path_str) = path.to_str() else {
            return Err(PlayerError::InvalidParameter(
                "subtitle path must be valid UTF-8".to_owned(),
            ));
        };
        if !as_secondary {
            let _ = self.set_property_flag("sub-visibility", true);
            return self.run_command(&["sub-add", path_str, "select"]);
        }
        let before_ids: Vec<i64> = self
            .query_tracks()
            .into_iter()
            .filter(|t| t.track_type == "sub")
            .map(|t| t.id)
            .collect();
        match path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(label) => self.run_command(&["sub-add", path_str, "auto", label])?,
            None => self.run_command(&["sub-add", path_str, "auto"])?,
        }
        let after_tracks = self.query_tracks();
        let _ = self.set_property_flag("secondary-sub-visibility", true);
        if let Some(new_id) = find_newly_added_sub_track_id(&before_ids, &after_tracks, path_str) {
            self.set_property_string("secondary-sid", &new_id.to_string())
        } else {
            self.set_property_string("secondary-sid", "auto")
        }
    }

    /// Adjusts live subtitle timing delay in milliseconds (`-10000..=10000` ms) via `sub-delay`.
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the property update.
    pub fn set_subtitle_delay_ms(&self, delay_ms: i32) -> Result<(), PlayerError> {
        let clamped = delay_ms.clamp(-10_000, 10_000);
        self.set_property_f64("sub-delay", f64::from(clamped) / 1000.0)
    }

    /// Applies full Subtitle Studio styling (`sub-font`, `sub-color`, `sub-border-size`,
    /// `sub-pos`, `sub-scale`, and `sub-back-color`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects core subtitle styling updates.
    pub fn set_caption_style_full(
        &self,
        font_family: Option<&str>,
        color_hex: &str,
        border_size: f32,
        pos_percent: u8,
        scale_percent: u16,
        background_opacity: u8,
    ) -> Result<(), PlayerError> {
        let font = font_family
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .unwrap_or("sans-serif");
        let color = normalize_mpv_hex_color(color_hex, "#FFFFFF");
        let border = if border_size.is_finite() {
            border_size.clamp(0.0, 6.0)
        } else {
            2.5
        };
        let pos = pos_percent.min(100);
        let scale = scale_percent.clamp(50, 300);
        let alpha = f32::from(background_opacity.min(100)) / 100.0;

        let _ = self.set_property_string("sub-font", font);
        let _ = self.set_property_string("sub-color", &color);
        let _ = self.set_property_f64("sub-border-size", f64::from(border));
        let _ = self.set_property_i64("sub-pos", i64::from(pos));
        let _ = self.set_property_f64("sub-scale", f64::from(scale) / 100.0);
        let _ = self.set_property_string("sub-back-color", &format!("0.0/0.0/0.0/{alpha:.3}"));
        Ok(())
    }

    /// Persists and applies the complete [`SubtitleStyleSettings`] Subtitle Studio configuration
    /// plus `scale_percent` (`50..=300`) live to `libmpv` best-effort so older builds gracefully
    /// skip unsupported properties.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if an internal error occurs.
    pub fn set_subtitle_style(
        &mut self,
        style: &SubtitleStyleSettings,
        scale_percent: u16,
    ) -> Result<(), PlayerError> {
        let font = style
            .font_family
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .unwrap_or_else(default_mpv_subtitle_font);
        let font_size = style.font_size.clamp(16, 96);
        let scale = scale_percent.clamp(50, 300);
        let text_color = format_mpv_argb_hex(&style.text_color_hex, style.text_opacity);
        let border_size = clamp_finite_f32(style.border_size, 0.0, 8.0, 2.4);
        let border_color = format_mpv_argb_hex(&style.border_color_hex, style.border_opacity);
        let shadow_offset = clamp_finite_f32(style.shadow_offset, 0.0, 8.0, 1.8);
        let shadow_color = format_mpv_argb_hex(&style.shadow_color_hex, style.shadow_opacity);
        let blur = clamp_finite_f32(style.blur, 0.0, 10.0, 0.3);
        let back_color = format_mpv_argb_hex(&style.background_color_hex, style.background_opacity);
        let spacing = clamp_finite_f32(style.letter_spacing, -2.0, 10.0, 0.0);
        let pos = style.vertical_pos_percent.min(100);
        let sec_pos = style.secondary_pos_percent.min(100);
        let sec_delay = style.secondary_delay_ms.clamp(-10_000, 10_000);
        let margin_x = style.margin_x.min(150);
        let margin_y = style.margin_y.min(150);

        let _ = self.set_property_string("sub-font", font);
        let _ = self.set_property_i64("sub-font-size", i64::from(font_size));
        let _ = self.set_property_f64("sub-scale", f64::from(scale) / 100.0);
        let _ = self.set_property_string("sub-bold", if style.bold { "yes" } else { "no" });
        let _ = self.set_property_string("sub-italic", if style.italic { "yes" } else { "no" });
        let _ = self.set_property_string("sub-color", &text_color);
        let _ = self.set_property_f64("sub-blur", f64::from(blur));
        let _ = self.set_property_f64("sub-spacing", f64::from(spacing));
        let _ = self.set_property_string("sub-align-x", style.align_x.mpv_value());
        let _ = self.set_property_string("sub-align-y", style.align_y.mpv_value());
        let _ = self.set_property_i64("sub-pos", i64::from(pos));
        let _ = self.set_property_i64("secondary-sub-pos", i64::from(sec_pos));
        let _ = self.set_property_f64("secondary-sub-delay", f64::from(sec_delay) / 1000.0);
        let _ = self.set_property_i64("sub-margin-x", i64::from(margin_x));
        let _ = self.set_property_i64("sub-margin-y", i64::from(margin_y));
        let _ = self.set_property_string(
            "sub-use-margins",
            if style.use_margins { "yes" } else { "no" },
        );
        let _ = self.set_property_string("sub-ass-override", style.ass_override.mpv_value());
        let _ = self.set_property_string(
            "sub-fix-timing",
            if style.fix_timing { "yes" } else { "no" },
        );

        match style.border_style {
            ecclesia_tube_core::SubtitleBorderStyle::OutlineAndShadow
                if style.background_opacity == 0 =>
            {
                let _ = self.set_property_string("sub-border-style", "outline-and-shadow");
                let _ = self.set_property_f64("sub-border-size", f64::from(border_size));
                let _ = self.set_property_f64("sub-outline-size", f64::from(border_size));
                let _ = self.set_property_string("sub-border-color", &border_color);
                let _ = self.set_property_string("sub-outline-color", &border_color);
                let _ = self.set_property_f64("sub-shadow-offset", f64::from(shadow_offset));
                let _ = self.set_property_string("sub-shadow-color", &shadow_color);
            }
            ecclesia_tube_core::SubtitleBorderStyle::OpaqueBox => {
                let pad = border_size.max(3.0);
                let _ = self.set_property_string("sub-border-style", "opaque-box");
                let _ = self.set_property_f64("sub-border-size", f64::from(pad));
                let _ = self.set_property_f64("sub-outline-size", f64::from(pad));
                let _ = self.set_property_string("sub-border-color", &back_color);
                let _ = self.set_property_string("sub-outline-color", &back_color);
                let _ = self.set_property_f64("sub-shadow-offset", f64::from(shadow_offset));
                let box_shadow = if shadow_offset > 0.05 && style.shadow_opacity > 0 {
                    shadow_color.as_str()
                } else {
                    "#00000000"
                };
                let _ = self.set_property_string("sub-back-color", box_shadow);
            }
            ecclesia_tube_core::SubtitleBorderStyle::BackgroundBox
            | ecclesia_tube_core::SubtitleBorderStyle::OutlineAndShadow => {
                if self
                    .set_property_string("sub-border-style", "background-box")
                    .is_ok()
                {
                    let _ = self.set_property_f64("sub-border-size", f64::from(border_size));
                    let _ = self.set_property_f64("sub-outline-size", f64::from(border_size));
                    let _ = self.set_property_string("sub-border-color", &border_color);
                    let _ = self.set_property_string("sub-outline-color", &border_color);
                    let _ = self
                        .set_property_f64("sub-shadow-offset", f64::from(shadow_offset.max(3.0)));
                    let _ = self.set_property_string("sub-back-color", &back_color);
                } else {
                    let pad = border_size.max(3.0);
                    let _ = self.set_property_string("sub-border-style", "opaque-box");
                    let _ = self.set_property_f64("sub-border-size", f64::from(pad));
                    let _ = self.set_property_f64("sub-outline-size", f64::from(pad));
                    let _ = self.set_property_string("sub-border-color", &back_color);
                    let _ = self.set_property_string("sub-outline-color", &back_color);
                    let _ = self.set_property_f64("sub-shadow-offset", 0.0);
                }
            }
        }

        self.subtitle_style = style.clone();
        Ok(())
    }

    /// Advances playback forward by exactly one decoded video frame (`frame-step`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the command.
    pub fn frame_step(&self) -> Result<(), PlayerError> {
        self.run_command(&["frame-step"])
    }

    /// Steps playback backward by exactly one decoded video frame (`frame-back-step`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if `libmpv` rejects the command.
    pub fn frame_back_step(&self) -> Result<(), PlayerError> {
        self.run_command(&["frame-back-step"])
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
                                if caption.language_code.trim().is_empty() {
                                    let _ = self.run_command(&[
                                        "sub-add",
                                        &caption.url,
                                        "auto",
                                        &caption.label,
                                    ]);
                                } else {
                                    let _ = self.run_command(&[
                                        "sub-add",
                                        &caption.url,
                                        "auto",
                                        &caption.label,
                                        &caption.language_code,
                                    ]);
                                }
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

    fn query_tracks(&self) -> Vec<MpvTrackEntry> {
        if let Some(json) = self.get_property_string("track-list")
            && let Ok(entries) = serde_json::from_str::<Vec<MpvTrackEntry>>(&json)
        {
            return entries;
        }
        let count = self.get_property_i64("track-list/count").unwrap_or(0);
        let mut out = Vec::new();
        for idx in 0..count.clamp(0, 128) {
            let Some(track_type) = self.get_property_string(&format!("track-list/{idx}/type"))
            else {
                continue;
            };
            let id = self
                .get_property_i64(&format!("track-list/{idx}/id"))
                .unwrap_or(0);
            let lang = self.get_property_string(&format!("track-list/{idx}/lang"));
            let title = self.get_property_string(&format!("track-list/{idx}/title"));
            let external_filename =
                self.get_property_string(&format!("track-list/{idx}/external-filename"));
            out.push(MpvTrackEntry {
                id,
                track_type,
                lang,
                title,
                external_filename,
            });
        }
        out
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

fn clamp_finite_f32(val: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if val.is_finite() {
        val.clamp(min, max)
    } else {
        fallback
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
    use ecclesia_tube_core::{AudioEqPreset, HdrToneMappingMode, VideoFilterPreset, VideoRotation};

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

    #[test]
    fn builds_ten_band_eq_and_mono_downmix_audio_filter_chain() {
        let eq = AudioEqualizerSettings {
            enabled: true,
            preset: AudioEqPreset::Custom,
            bands_db: [-15.0, 0.0, 0.04, 2.5, 0.0, -3.2, 0.0, 14.0, f32::NAN, -0.1],
            mono_downmix: true,
        };
        let audio = AudioEnhancementSettings {
            boost_enabled: true,
            volume_boost: 2.0,
            bass_boost_db: 4.0,
            compressor_limiter: true,
        };

        let af = build_mpv_audio_filter_chain_with_eq(audio, &eq, true, true);
        assert!(af.contains("lavfi=[lowshelf=f=120:g=4.0]"));
        assert!(af.contains("lavfi=[equalizer=f=32:t=q:w=1.4:g=-12.0]"));
        assert!(!af.contains("equalizer=f=64:"));
        assert!(!af.contains("equalizer=f=125:"));
        assert!(af.contains("lavfi=[equalizer=f=250:t=q:w=1.4:g=2.5]"));
        assert!(af.contains("lavfi=[equalizer=f=1000:t=q:w=1.4:g=-3.2]"));
        assert!(af.contains("lavfi=[equalizer=f=4000:t=q:w=1.4:g=12.0]"));
        assert!(!af.contains("equalizer=f=8000:"));
        assert!(af.contains("lavfi=[equalizer=f=16000:t=q:w=1.4:g=-0.1]"));
        assert!(af.contains("lavfi=[pan=mono|c0=0.5*c0+0.5*c1]"));
        assert!(af.contains("dynaudnorm"));
        assert!(af.contains("silenceremove="));
        assert!(af.contains("lavfi=[alimiter=limit=0.95]"));

        // Mono downmix works independently even when EQ bands are disabled.
        let mono_only = AudioEqualizerSettings {
            enabled: false,
            preset: AudioEqPreset::VoiceClarity,
            bands_db: AudioEqPreset::VoiceClarity.bands_db(),
            mono_downmix: true,
        };
        let af_mono = build_mpv_audio_filter_chain_with_eq(
            AudioEnhancementSettings::default(),
            &mono_only,
            false,
            false,
        );
        assert_eq!(af_mono, "lavfi=[pan=mono|c0=0.5*c0+0.5*c1]");

        // Full preset emits every non-zero band from ISO frequencies.
        let sermon_eq = AudioEqualizerSettings::from_preset(AudioEqPreset::SermonWarmth);
        let af_sermon = build_mpv_audio_filter_chain_with_eq(
            AudioEnhancementSettings::default(),
            &sermon_eq,
            false,
            false,
        );
        assert!(af_sermon.contains("equalizer=f=32:t=q:w=1.4:g=-2.0"));
        assert!(af_sermon.contains("equalizer=f=2000:t=q:w=1.4:g=3.5"));
        assert!(!af_sermon.contains("pan=mono"));
    }

    #[test]
    fn builds_video_shader_filter_chains_and_maps_hdr_tone_modes() {
        let base_filters = VideoFilterSettings::default();
        let base_transform = VideoTransformSettings::default();

        // Off with negligible sharpen emits empty chain.
        let off_zero = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::Off,
            sharpen_amount: 0.04,
            ..VideoQualityShaderSettings::default()
        };
        assert!(
            build_mpv_video_filter_chain_with_shaders(&base_filters, base_transform, &off_zero)
                .is_empty()
        );

        // Off with explicit sharpen emits CAS filter.
        let off_sharpen = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::Off,
            sharpen_amount: 0.40,
            ..VideoQualityShaderSettings::default()
        };
        assert_eq!(
            build_mpv_video_filter_chain_with_shaders(&base_filters, base_transform, &off_sharpen),
            "lavfi=[cas=strength=0.40]"
        );

        // CrispSharpen scales 0.35 + sharpen*0.45.
        let crisp_base = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::CrispSharpen,
            sharpen_amount: 0.0,
            ..VideoQualityShaderSettings::default()
        };
        assert_eq!(
            build_mpv_video_filter_chain_with_shaders(&base_filters, base_transform, &crisp_base),
            "lavfi=[cas=strength=0.35]"
        );
        let crisp_max = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::CrispSharpen,
            sharpen_amount: 1.0,
            ..VideoQualityShaderSettings::default()
        };
        assert_eq!(
            build_mpv_video_filter_chain_with_shaders(&base_filters, base_transform, &crisp_max),
            "lavfi=[cas=strength=0.80]"
        );

        // CinemaCas scales 0.50 + sharpen*0.40 and composes with transforms/filters.
        let cinema = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::CinemaCas,
            sharpen_amount: 1.0,
            ..VideoQualityShaderSettings::default()
        };
        let flipped = VideoTransformSettings {
            flip_horizontal: true,
            ..VideoTransformSettings::default()
        };
        assert_eq!(
            build_mpv_video_filter_chain_with_shaders(&base_filters, flipped, &cinema),
            "hflip,lavfi=[cas=strength=0.90]"
        );

        // DebandSmooth emits gradfun plus optional CAS when sharpen >= 0.05.
        let deband_only = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::DebandSmooth,
            sharpen_amount: 0.0,
            ..VideoQualityShaderSettings::default()
        };
        assert_eq!(
            build_mpv_video_filter_chain_with_shaders(&base_filters, base_transform, &deband_only),
            "lavfi=[gradfun=strength=1.2:radius=16]"
        );
        let deband_plus_cas = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::DebandSmooth,
            sharpen_amount: 0.25,
            ..VideoQualityShaderSettings::default()
        };
        assert_eq!(
            build_mpv_video_filter_chain_with_shaders(
                &base_filters,
                base_transform,
                &deband_plus_cas
            ),
            "lavfi=[gradfun=strength=1.2:radius=16],lavfi=[cas=strength=0.25]"
        );

        // AnimeDetail emits unsharp mask.
        let anime = VideoQualityShaderSettings {
            upscale_preset: VideoUpscalePreset::AnimeDetail,
            ..VideoQualityShaderSettings::default()
        };
        assert_eq!(
            build_mpv_video_filter_chain_with_shaders(&base_filters, base_transform, &anime),
            "lavfi=[unsharp=5:5:0.85:5:5:0.0]"
        );

        // Verify HDR tone-mapping values match mpv's `tone-mapping` property names.
        assert_eq!(HdrToneMappingMode::Auto.mpv_value(), "auto");
        assert_eq!(HdrToneMappingMode::Bt2390.mpv_value(), "bt.2390");
        assert_eq!(HdrToneMappingMode::Spline.mpv_value(), "spline");
        assert_eq!(HdrToneMappingMode::Reinhard.mpv_value(), "reinhard");
        assert_eq!(HdrToneMappingMode::Hable.mpv_value(), "hable");
        assert_eq!(HdrToneMappingMode::Clip.mpv_value(), "clip");

        // Verify platform GLSL shader separator and hex color normalization.
        let joined =
            format_glsl_shaders_list(&["  a.glsl ".to_owned(), String::new(), "b.glsl".to_owned()]);
        let expected_sep = if cfg!(windows) { ";" } else { ":" };
        assert_eq!(joined, format!("a.glsl{expected_sep}b.glsl"));
        assert!(format_glsl_shaders_list(&[]).is_empty());

        assert_eq!(normalize_mpv_hex_color("#aabbcc", "#FFFFFF"), "#AABBCC");
        assert_eq!(normalize_mpv_hex_color("ff00aa", "#FFFFFF"), "#FF00AA");
        assert_eq!(normalize_mpv_hex_color("not-a-color", "#FFFFFF"), "#FFFFFF");
    }

    #[test]
    fn resolves_secondary_subtitle_track_ids_across_tracks_and_captions() {
        let tracks = vec![
            MpvTrackEntry {
                id: 1,
                track_type: "video".to_owned(),
                lang: None,
                title: None,
                external_filename: None,
            },
            MpvTrackEntry {
                id: 1,
                track_type: "sub".to_owned(),
                lang: Some("en-US".to_owned()),
                title: Some("English".to_owned()),
                external_filename: Some("https://example.invalid/en.vtt".to_owned()),
            },
            MpvTrackEntry {
                id: 2,
                track_type: "sub".to_owned(),
                lang: Some("es-419".to_owned()),
                title: Some("Spanish".to_owned()),
                external_filename: Some("https://example.invalid/es.vtt".to_owned()),
            },
        ];
        let captions = vec![
            CaptionTrack {
                language_code: "en".to_owned(),
                label: "English".to_owned(),
                url: "https://example.invalid/en.vtt".to_owned(),
                is_auto_generated: false,
            },
            CaptionTrack {
                language_code: "fr".to_owned(),
                label: "French".to_owned(),
                url: "https://example.invalid/fr.vtt".to_owned(),
                is_auto_generated: false,
            },
        ];

        assert_eq!(
            find_matching_sub_track_id(&tracks, &captions, "es").as_deref(),
            Some("2")
        );
        assert_eq!(
            find_matching_sub_track_id(&tracks, &captions, "Spanish").as_deref(),
            Some("2")
        );
        assert_eq!(
            find_matching_sub_track_id(&tracks, &captions, "fr").as_deref(),
            Some("2")
        );
        assert_eq!(find_matching_sub_track_id(&tracks, &captions, "de"), None);

        let before = vec![1i64];
        assert_eq!(
            find_newly_added_sub_track_id(&before, &tracks, "https://example.invalid/es.vtt"),
            Some(2)
        );
    }

    #[test]
    fn formats_mpv_argb_hex_with_opacity_and_safe_fallback() {
        assert_eq!(format_mpv_argb_hex("#FFFFFF", 100), "#FFFFFFFF");
        assert_eq!(format_mpv_argb_hex("#000000", 0), "#00000000");
        assert_eq!(format_mpv_argb_hex("#ffd84d", 50), "#80FFD84D");
        assert_eq!(format_mpv_argb_hex("00aaff", 120), "#FF00AAFF");
        assert_eq!(format_mpv_argb_hex("#33112233", 100), "#FF112233");
        assert_eq!(format_mpv_argb_hex("not-hex", 75), "#BFFFFFFF");
        assert_eq!(format_mpv_argb_hex("", 0), "#00FFFFFF");
    }

    #[test]
    fn normalizes_youtube_timedtext_urls_to_webvtt_for_libmpv() {
        assert_eq!(
            normalize_mpv_subtitle_url("https://www.youtube.com/api/timedtext?v=abc123&lang=en"),
            "https://www.youtube.com/api/timedtext?v=abc123&lang=en&fmt=vtt"
        );
        assert_eq!(
            normalize_mpv_subtitle_url(
                "https://www.youtube.com/api/timedtext?v=abc123&lang=en&fmt=vtt"
            ),
            "https://www.youtube.com/api/timedtext?v=abc123&lang=en&fmt=vtt"
        );
        assert_eq!(
            normalize_mpv_subtitle_url("https://www.youtube.com/api/timedtext"),
            "https://www.youtube.com/api/timedtext?fmt=vtt"
        );
        assert_eq!(
            normalize_mpv_subtitle_url("https://example.invalid/captions/en.srt"),
            "https://example.invalid/captions/en.srt"
        );
        assert_eq!(
            normalize_mpv_subtitle_url("C:\\captions\\sermon.ass"),
            "C:\\captions\\sermon.ass"
        );
        assert!(!default_mpv_subtitle_font().is_empty());
    }
}
