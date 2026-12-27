//! Pure-native thread-safe `libmpv` double-buffered async BGRA render engine
//! (`MPV_RENDER_API_TYPE_SW`) paired with [`StreamProxy`] for direct Direct2D video playback
//! and 0ms native screenshots.
//!
//! Architecture for maximum smoothness and minimal RAM/CPU:
//! - Initializes `libmpv` with mandatory `vo=libmpv` and best-effort high-speed 4K options
//!   (`hwdec=auto-copy`, `sws-scaler=bilinear`, `vd-lavc-threads=0`, `vd-lavc-fast=yes`,
//!   `video-sync=audio`, `autosync=30`, `mc=0.1`, `hr-seek-demuxer-offset=0.25`,
//!   `demuxer-readahead-secs=45`, `demuxer-max-bytes=256MiB`, `demuxer-max-back-bytes=64MiB`,
//!   `volume-max=1000`), cleanly tolerating script-less Windows `libmpv-2.dll` builds that omit
//!   Lua script options (`osc`, `ytdl`) and iterating through all discovered candidates until one
//!   fully initializes `mpv_initialize` + `mpv_render_context_create("sw")`.
//! - Runs `mpv_render_context_render(...)` exclusively on a dedicated background worker thread
//!   woken by `mpv_render_context_set_update_callback` (0.0% CPU while paused/idle), rendering
//!   into an exclusive back buffer and swapping `front` / `back` buffers in < 1 microsecond.
//! - The UI thread (`NativeComponent::draw`) NEVER runs `mpv_render_context_render` and NEVER
//!   blocks on playback control locks; it only borrows the ready front BGRA slice for Direct2D
//!   `CopyFromMemory` (< 0.3 ms).

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ecclesia_tube_core::{
    AbLoopRange, AudioEnhancementSettings, AudioEqualizerSettings, AutoplayPolicy, CaptionTrack,
    HdrToneMappingMode, PlaybackState, PlayerError, PlayerSettings, ScreenshotFormat,
    StreamFormatMode, StreamManifest, SubtitleBorderStyle, SubtitleStyleSettings,
    VideoFilterSettings, VideoQualityShaderSettings, VideoTransformSettings,
};
use libloading::Library;
use serde::{Deserialize, Serialize};

use crate::PlayerCoordinatorError;
use crate::mpv::{
    MAX_PLAYBACK_RATE, MAX_VOLUME_BOOST, MIN_PLAYBACK_RATE, MIN_VOLUME_BOOST, MPV_API_VERSION_MIN,
    MpvTrackEntry, build_mpv_audio_filter_chain_with_eq, build_mpv_video_filter_chain_with_shaders,
    check_mpv_rc, default_mpv_subtitle_font, discover_libmpv_candidates,
    find_matching_sub_track_id, find_newly_added_sub_track_id, format_glsl_shaders_list,
    format_mpv_argb_hex, map_filter_multiplier_to_mpv, map_hue_deg_to_mpv, normalize_mpv_hex_color,
    normalize_mpv_subtitle_url, to_cstring, validate_subtitle_extension,
};
use crate::stream_proxy::StreamProxy;
use crate::telemetry::select_media_streams_with_prefs;

/// `libmpv` software render API type identifier (`MPV_RENDER_API_TYPE_SW`).
pub const MPV_RENDER_API_TYPE_SW: &str = "sw";

/// Maximum software-render backing width in pixels (caps 4K HiDPI upload cost; GPU scales cleanly).
pub const MAX_SW_RENDER_WIDTH: u32 = 1920;

/// Maximum software-render backing height in pixels.
pub const MAX_SW_RENDER_HEIGHT: u32 = 1080;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_START_FILE: c_int = 6;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;

const MPV_END_FILE_REASON_EOF: c_int = 0;
const MPV_END_FILE_REASON_STOP: c_int = 2;
const MPV_END_FILE_REASON_ERROR: c_int = 4;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

const MPV_RENDER_UPDATE_FRAME: u64 = 1;

const SW_API_TYPE_BYTES: &[u8] = b"sw\0";
const SW_PIXEL_FORMAT_BGRA_BYTES: &[u8] = b"bgra\0";

#[repr(C)]
struct MpvHandle {
    _opaque: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _opaque: [u8; 0],
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    _error: c_int,
    _reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
    _playlist_entry_id: i64,
    _playlist_insert_id: i64,
    _playlist_insert_num_entries: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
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

type MpvRenderUpdateFn = unsafe extern "C" fn(*mut c_void);
type FnRenderContextCreate =
    unsafe extern "C" fn(*mut *mut MpvRenderContext, *mut MpvHandle, *mut MpvRenderParam) -> c_int;
type FnRenderContextSetUpdateCallback =
    unsafe extern "C" fn(*mut MpvRenderContext, Option<MpvRenderUpdateFn>, *mut c_void);
type FnRenderContextUpdate = unsafe extern "C" fn(*mut MpvRenderContext) -> u64;
type FnRenderContextRender =
    unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int;
type FnRenderContextReportSwap = unsafe extern "C" fn(*mut MpvRenderContext);
type FnRenderContextFree = unsafe extern "C" fn(*mut MpvRenderContext);

struct MpvRenderFnTable {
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
    render_context_create: FnRenderContextCreate,
    render_context_set_update_callback: FnRenderContextSetUpdateCallback,
    render_context_update: FnRenderContextUpdate,
    render_context_render: FnRenderContextRender,
    render_context_report_swap: FnRenderContextReportSwap,
    render_context_free: FnRenderContextFree,
}

struct MpvRenderLibrary {
    fns: MpvRenderFnTable,
    resolved_path: PathBuf,
    // Keep the loaded OS dynamic library mapped until after all handles are destroyed.
    _library: Library,
}

impl MpvRenderLibrary {
    fn load(candidate: &Path) -> Result<Arc<Self>, PlayerCoordinatorError> {
        // SAFETY: Standard OS dynamic library loading for a discovered `libmpv` binary.
        let library = unsafe { Library::new(candidate) }.map_err(|err| {
            PlayerCoordinatorError::LibmpvLoad {
                path: candidate.to_path_buf(),
                detail: err.to_string(),
            }
        })?;

        let map_err = |sym: &str, err: libloading::Error| PlayerCoordinatorError::LibmpvLoad {
            path: candidate.to_path_buf(),
            detail: format!("missing symbol `{sym}`: {err}"),
        };

        // SAFETY: All symbols match the stable `mpv/client.h` and `mpv/render.h` C ABIs.
        let fns = unsafe {
            MpvRenderFnTable {
                client_api_version: *library
                    .get::<FnClientApiVersion>(b"mpv_client_api_version\0")
                    .map_err(|e| map_err("mpv_client_api_version", e))?,
                create: *library
                    .get::<FnCreate>(b"mpv_create\0")
                    .map_err(|e| map_err("mpv_create", e))?,
                initialize: *library
                    .get::<FnInitialize>(b"mpv_initialize\0")
                    .map_err(|e| map_err("mpv_initialize", e))?,
                set_option_string: *library
                    .get::<FnSetOptionString>(b"mpv_set_option_string\0")
                    .map_err(|e| map_err("mpv_set_option_string", e))?,
                set_property_string: *library
                    .get::<FnSetPropertyString>(b"mpv_set_property_string\0")
                    .map_err(|e| map_err("mpv_set_property_string", e))?,
                get_property_string: *library
                    .get::<FnGetPropertyString>(b"mpv_get_property_string\0")
                    .map_err(|e| map_err("mpv_get_property_string", e))?,
                set_property: *library
                    .get::<FnSetProperty>(b"mpv_set_property\0")
                    .map_err(|e| map_err("mpv_set_property", e))?,
                get_property: *library
                    .get::<FnGetProperty>(b"mpv_get_property\0")
                    .map_err(|e| map_err("mpv_get_property", e))?,
                command: *library
                    .get::<FnCommand>(b"mpv_command\0")
                    .map_err(|e| map_err("mpv_command", e))?,
                wait_event: *library
                    .get::<FnWaitEvent>(b"mpv_wait_event\0")
                    .map_err(|e| map_err("mpv_wait_event", e))?,
                free: *library
                    .get::<FnFree>(b"mpv_free\0")
                    .map_err(|e| map_err("mpv_free", e))?,
                terminate_destroy: *library
                    .get::<FnTerminateDestroy>(b"mpv_terminate_destroy\0")
                    .map_err(|e| map_err("mpv_terminate_destroy", e))?,
                render_context_create: *library
                    .get::<FnRenderContextCreate>(b"mpv_render_context_create\0")
                    .map_err(|e| map_err("mpv_render_context_create", e))?,
                render_context_set_update_callback: *library
                    .get::<FnRenderContextSetUpdateCallback>(
                        b"mpv_render_context_set_update_callback\0",
                    )
                    .map_err(|e| map_err("mpv_render_context_set_update_callback", e))?,
                render_context_update: *library
                    .get::<FnRenderContextUpdate>(b"mpv_render_context_update\0")
                    .map_err(|e| map_err("mpv_render_context_update", e))?,
                render_context_render: *library
                    .get::<FnRenderContextRender>(b"mpv_render_context_render\0")
                    .map_err(|e| map_err("mpv_render_context_render", e))?,
                render_context_report_swap: *library
                    .get::<FnRenderContextReportSwap>(b"mpv_render_context_report_swap\0")
                    .map_err(|e| map_err("mpv_render_context_report_swap", e))?,
                render_context_free: *library
                    .get::<FnRenderContextFree>(b"mpv_render_context_free\0")
                    .map_err(|e| map_err("mpv_render_context_free", e))?,
            }
        };

        Ok(Arc::new(Self {
            fns,
            resolved_path: candidate.to_path_buf(),
            _library: library,
        }))
    }
}

/// Borrowed view of the latest rendered BGRA video frame ready for Direct2D upload.
#[derive(Debug, Clone, Copy)]
pub struct VideoFrameRef<'a> {
    /// Pixel width of the rendered frame.
    pub width: u32,
    /// Pixel height of the rendered frame.
    pub height: u32,
    /// Row stride in bytes (`width * 4`).
    pub stride: u32,
    /// Tightly packed `DXGI_FORMAT_B8G8R8A8_UNORM` pixel bytes (`width * height * 4`).
    pub bgra: &'a [u8],
    /// Monotonic frame generation counter (increments only when `libmpv` renders a new frame).
    pub generation: u64,
}

/// Owned snapshot of a decoded video frame captured from [`MpvRenderEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFrame {
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Packed 4-byte-per-pixel data (`BGRA` or `RGBA` depending on the capture helper called).
    pub pixels: Vec<u8>,
}

/// Live playback state and Stats for Nerds telemetry polled from [`MpvRenderEngine`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativePlaybackTelemetry {
    /// Current playback lifecycle state.
    pub state: PlaybackState,
    /// Current playback position in seconds.
    pub position_secs: f64,
    /// Total known media duration in seconds.
    pub duration_secs: Option<f64>,
    /// Buffered horizon in seconds (`position_secs + cache_duration_secs`).
    pub buffered_secs: f64,
    /// Base linear volume (`0.0..=1.0`).
    pub volume: f32,
    /// Active volume boost multiplier (`1.0..=10.0`).
    pub volume_boost: f32,
    /// Whether audio output is muted.
    pub muted: bool,
    /// Active playback speed multiplier (`0.07..=16.0`).
    pub playback_rate: f32,
    /// Whether continuous whole-video looping is enabled.
    pub looping: bool,
    /// Whether audio-only mode (`vid=no`) is active.
    pub audio_only: bool,
    /// Decoded video frame width in pixels, if known.
    pub width: Option<u32>,
    /// Decoded video frame height in pixels, if known.
    pub height: Option<u32>,
    /// Active video codec name reported by `libmpv`.
    pub video_codec: Option<String>,
    /// Active audio codec name reported by `libmpv`.
    pub audio_codec: Option<String>,
    /// Active hardware decoder backend reported by `libmpv`.
    pub hwdec_active: Option<String>,
    /// Estimated live rendered frame rate.
    pub fps: Option<f64>,
    /// Total dropped video frames since load.
    pub dropped_frames: u64,
    /// Ahead demuxer cache duration in seconds.
    pub cache_duration_secs: Option<f64>,
    /// Active native `libmpv` subtitle track ID (`sid > 0`) while `sub-visibility` is enabled.
    pub active_sub_track_id: Option<i64>,
    /// Last playback error message, if any.
    pub error: Option<String>,
}

impl Default for NativePlaybackTelemetry {
    fn default() -> Self {
        Self {
            state: PlaybackState::Idle,
            position_secs: 0.0,
            duration_secs: None,
            buffered_secs: 0.0,
            volume: 1.0,
            volume_boost: 1.0,
            muted: false,
            playback_rate: 1.0,
            looping: false,
            audio_only: false,
            width: None,
            height: None,
            video_codec: None,
            audio_codec: None,
            hwdec_active: None,
            fps: None,
            dropped_frames: 0,
            cache_duration_secs: None,
            active_sub_track_id: None,
            error: None,
        }
    }
}

/// Computes bounded even-aligned software render dimensions inside [`MAX_SW_RENDER_WIDTH`] x
/// [`MAX_SW_RENDER_HEIGHT`] preserving the viewport aspect ratio.
#[must_use]
pub fn compute_sw_render_dimensions(viewport_w: u32, viewport_h: u32) -> (u32, u32) {
    let w = viewport_w.max(1);
    let h = viewport_h.max(1);
    let scale = (MAX_SW_RENDER_WIDTH as f64 / f64::from(w))
        .min(MAX_SW_RENDER_HEIGHT as f64 / f64::from(h))
        .min(1.0);
    let mut rw = (f64::from(w) * scale).round().max(1.0) as u32;
    let mut rh = (f64::from(h) * scale).round().max(1.0) as u32;
    if rw >= 2 {
        rw &= !1;
    }
    if rh >= 2 {
        rh &= !1;
    }
    (rw.max(1), rh.max(1))
}

/// Encodes a tightly packed BGRA (`DXGI_FORMAT_B8G8R8A8_UNORM`) video frame into opaque PNG bytes.
///
/// # Errors
/// Returns [`PlayerError::InvalidParameter`] if dimensions/buffer length mismatch, or
/// [`PlayerError::Internal`] if PNG encoding fails.
pub fn encode_bgra_to_png(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>, PlayerError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(bgra.len()) {
        return Err(PlayerError::InvalidParameter(format!(
            "invalid BGRA frame dimensions {width}x{height} for {} bytes",
            bgra.len()
        )));
    }

    let mut rgba = vec![0u8; bgra.len()];
    let (src_pixels, _) = bgra.as_chunks::<4>();
    let (dst_pixels, _) = rgba.as_chunks_mut::<4>();
    for (src, dst) in src_pixels.iter().zip(dst_pixels.iter_mut()) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }

    let mut out = Vec::with_capacity(bgra.len() / 3);
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| PlayerError::Internal(format!("png header write failed: {err}")))?;
        writer
            .write_image_data(&rgba)
            .map_err(|err| PlayerError::Internal(format!("png pixel write failed: {err}")))?;
    }
    Ok(out)
}

/// Encodes a tightly packed BGRA (`DXGI_FORMAT_B8G8R8A8_UNORM`) video frame into the requested
/// [`ScreenshotFormat`] (`Png`, `Jpeg` honoring `quality` `1..=100`, or lossless `Webp`).
///
/// # Errors
/// Returns [`PlayerError::InvalidParameter`] on dimension mismatch or [`PlayerError::Internal`]
/// if encoding fails.
pub fn encode_bgra_frame(
    width: u32,
    height: u32,
    bgra: &[u8],
    format: ScreenshotFormat,
    quality: u8,
) -> Result<Vec<u8>, PlayerError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(bgra.len()) {
        return Err(PlayerError::InvalidParameter(format!(
            "invalid BGRA frame dimensions {width}x{height} for {} bytes",
            bgra.len()
        )));
    }

    match format {
        ScreenshotFormat::Png => encode_bgra_to_png(width, height, bgra),
        ScreenshotFormat::Jpeg => {
            let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
            let (src_pixels, _) = bgra.as_chunks::<4>();
            for src in src_pixels {
                rgb.push(src[2]);
                rgb.push(src[1]);
                rgb.push(src[0]);
            }
            let mut out = Vec::with_capacity(rgb.len() / 6);
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
            encoder
                .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
                .map_err(|err| PlayerError::Internal(format!("jpeg encode failed: {err}")))?;
            Ok(out)
        }
        ScreenshotFormat::Webp => {
            let mut rgba = vec![0u8; bgra.len()];
            let (src_pixels, _) = bgra.as_chunks::<4>();
            let (dst_pixels, _) = rgba.as_chunks_mut::<4>();
            for (src, dst) in src_pixels.iter().zip(dst_pixels.iter_mut()) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
            let mut out = Vec::with_capacity(bgra.len() / 3);
            let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
            encoder
                .encode(&rgba, width, height, image::ExtendedColorType::Rgba8)
                .map_err(|err| PlayerError::Internal(format!("webp encode failed: {err}")))?;
            Ok(out)
        }
    }
}

type FrameWaker = Arc<dyn Fn() + Send + Sync>;

struct SurfaceRegistration {
    id: u64,
    waker: FrameWaker,
    size: Option<(u32, u32)>,
}

/// Coalescing window for rapid drag-seeks (`40 ms`): first click dispatches in 0 ms, rapid drags
/// coalesce intermediate positions so `libmpv` never queues stale seeks.
const SEEK_COALESCE_INTERVAL: Duration = Duration::from_millis(40);

#[derive(Default)]
struct SeekQueueState {
    pending: Option<(f64, bool)>,
    last_dispatch: Option<Instant>,
    stop: bool,
}

#[derive(Default)]
struct RenderWakeFlags {
    frame_dirty: bool,
    force_rerender: bool,
    stop: bool,
}

struct RenderSignalState {
    target_width: AtomicU32,
    target_height: AtomicU32,
    audio_only: AtomicBool,
    wake_lock: Mutex<RenderWakeFlags>,
    wake_cv: Condvar,
    seek_lock: Mutex<SeekQueueState>,
    seek_cv: Condvar,
    next_waker_id: AtomicU64,
    wakers: Mutex<Vec<SurfaceRegistration>>,
}

impl RenderSignalState {
    fn new() -> Self {
        Self {
            target_width: AtomicU32::new(1280),
            target_height: AtomicU32::new(720),
            audio_only: AtomicBool::new(false),
            wake_lock: Mutex::new(RenderWakeFlags::default()),
            wake_cv: Condvar::new(),
            seek_lock: Mutex::new(SeekQueueState::default()),
            seek_cv: Condvar::new(),
            next_waker_id: AtomicU64::new(1),
            wakers: Mutex::new(Vec::new()),
        }
    }

    fn clear_pending_seek(&self) {
        if let Ok(mut seek) = self.seek_lock.lock() {
            seek.pending = None;
            seek.last_dispatch = None;
        }
    }

    fn signal_frame_dirty(&self) {
        if let Ok(mut flags) = self.wake_lock.lock() {
            flags.frame_dirty = true;
        }
        self.wake_cv.notify_one();
    }

    fn signal_force_rerender(&self) {
        if let Ok(mut flags) = self.wake_lock.lock() {
            flags.frame_dirty = true;
            flags.force_rerender = true;
        }
        self.wake_cv.notify_one();
    }

    fn apply_target_size(&self, rw: u32, rh: u32) {
        let prev_w = self.target_width.swap(rw, Ordering::AcqRel);
        let prev_h = self.target_height.swap(rh, Ordering::AcqRel);
        if prev_w != rw || prev_h != rh {
            self.signal_force_rerender();
        }
    }

    fn update_surface_size(&self, surface_id: u64, rw: u32, rh: u32) {
        let mut best: Option<(u32, u32)> = None;
        if let Ok(mut list) = self.wakers.lock() {
            let mut found = false;
            for entry in list.iter_mut() {
                if entry.id == surface_id {
                    entry.size = Some((rw, rh));
                    found = true;
                }
                if let Some((w, h)) = entry.size {
                    best = pick_larger_surface(best, (w, h));
                }
            }
            if !found {
                best = Some((rw, rh));
            }
        }
        let (target_w, target_h) = best.unwrap_or((rw, rh));
        self.apply_target_size(target_w, target_h);
    }

    fn remove_surface(&self, surface_id: u64) {
        let mut best: Option<(u32, u32)> = None;
        if let Ok(mut list) = self.wakers.lock() {
            list.retain(|entry| entry.id != surface_id);
            for entry in list.iter() {
                if let Some((w, h)) = entry.size {
                    best = pick_larger_surface(best, (w, h));
                }
            }
        }
        if let Some((target_w, target_h)) = best {
            self.apply_target_size(target_w, target_h);
        }
    }

    fn wake_ui_surfaces(&self) {
        let snapshot: Vec<FrameWaker> = self
            .wakers
            .lock()
            .map(|list| list.iter().map(|entry| Arc::clone(&entry.waker)).collect())
            .unwrap_or_default();
        for cb in snapshot {
            cb();
        }
    }
}

fn pick_larger_surface(current: Option<(u32, u32)>, candidate: (u32, u32)) -> Option<(u32, u32)> {
    match current {
        Some((cw, ch))
            if u64::from(cw) * u64::from(ch) >= u64::from(candidate.0) * u64::from(candidate.1) =>
        {
            Some((cw, ch))
        }
        _ => Some(candidate),
    }
}

/// Callback invoked by `libmpv`'s internal render thread whenever a fresh video frame is ready.
///
/// Per `mpv/render.h`, this callback MUST NOT invoke any `mpv_*` API function; it only flips the
/// worker condition variable so our dedicated background render worker wakes and renders off-UI.
unsafe extern "C" fn on_mpv_render_update(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: `ctx` is a valid `Arc::into_raw` pointer kept alive until after the render worker
    // clears the callback, frees `mpv_render_context`, and joins in `MpvRenderSession::drop`.
    let signal = unsafe { &*ctx.cast::<RenderSignalState>() };
    signal.signal_frame_dirty();
}

/// Shared front frame buffer swapped in < 1 microsecond by the background render worker and read
/// by the Direct2D UI thread (`CopyFromMemory`) without touching playback control locks.
#[derive(Default)]
struct FrontFrameSlot {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
    generation: u64,
    has_frame: bool,
}

/// Thread-safe handle wrapper (`mpv_handle` is explicitly thread-safe per `mpv/client.h`).
struct MpvCoreHandle {
    handle: NonNull<MpvHandle>,
    lib: Arc<MpvRenderLibrary>,
}

// SAFETY: Per `mpv/client.h`, `mpv_handle` is thread-safe for concurrent API calls, and its
// lifetime is reference-counted so `mpv_terminate_destroy` runs strictly after the render worker
// frees `mpv_render_context` and drops its `Arc<MpvCoreHandle>`.
unsafe impl Send for MpvCoreHandle {}
// SAFETY: Same thread-safety guarantee from `mpv/client.h`.
unsafe impl Sync for MpvCoreHandle {}

impl Drop for MpvCoreHandle {
    fn drop(&mut self) {
        // SAFETY: Called only when both control state and render worker have dropped their `Arc`,
        // strictly after `mpv_render_context_free` has returned.
        unsafe {
            (self.lib.fns.terminate_destroy)(self.handle.as_ptr());
        }
    }
}

/// Sendable wrapper transferring sole ownership of `mpv_render_context` to the render worker.
struct OwnedRenderContext {
    ptr: NonNull<MpvRenderContext>,
}

// SAFETY: `mpv_render_context` is moved once to its single dedicated worker thread, which owns
// all `update`/`render`/`report_swap`/`free` calls until exit.
unsafe impl Send for OwnedRenderContext {}

struct MpvRenderSession {
    core: Arc<MpvCoreHandle>,
    signal: Arc<RenderSignalState>,
    callback_ctx: *const RenderSignalState,
    worker: Option<JoinHandle<()>>,
    seek_worker: Option<JoinHandle<()>>,
}

// SAFETY: `MpvRenderSession` coordinates teardown via its `Arc<RenderSignalState>` and joins the
// worker threads before releasing `callback_ctx` and `core`.
unsafe impl Send for MpvRenderSession {}

impl Drop for MpvRenderSession {
    fn drop(&mut self) {
        if let Ok(mut flags) = self.signal.wake_lock.lock() {
            flags.stop = true;
        }
        self.signal.wake_cv.notify_all();
        if let Ok(mut seek) = self.signal.seek_lock.lock() {
            seek.stop = true;
            seek.pending = None;
        }
        self.signal.seek_cv.notify_all();
        if let Some(handle) = self.seek_worker.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        if !self.callback_ctx.is_null() {
            // SAFETY: Worker has joined after clearing callback and freeing `mpv_render_context`.
            unsafe {
                drop(Arc::from_raw(self.callback_ctx));
            }
            self.callback_ctx = std::ptr::null();
        }
        // `self.core` drops last -> calls `mpv_terminate_destroy` after `mpv_render_context_free`.
    }
}

impl MpvRenderSession {
    fn open(
        explicit_libmpv: Option<&Path>,
        packs_dir: Option<&Path>,
        proxy_url: Option<&str>,
        signal: &Arc<RenderSignalState>,
        front: &Arc<Mutex<FrontFrameSlot>>,
    ) -> Result<Self, PlayerError> {
        let candidates = discover_libmpv_candidates(explicit_libmpv, packs_dir);
        let mut last_err =
            String::from("libmpv-2.dll was not found in packs, app folder, PATH, or system dirs");

        for candidate in candidates {
            let has_parent = candidate
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty());
            if has_parent && !candidate.is_file() {
                continue;
            }
            match Self::try_open_candidate(&candidate, proxy_url, signal, front) {
                Ok(session) => return Ok(session),
                Err(err) => {
                    log::debug!("libmpv candidate {} rejected: {err}", candidate.display());
                    last_err = err.to_string();
                }
            }
        }

        Err(PlayerError::EngineUnavailable(last_err))
    }

    fn try_open_candidate(
        candidate: &Path,
        proxy_url: Option<&str>,
        signal: &Arc<RenderSignalState>,
        front: &Arc<Mutex<FrontFrameSlot>>,
    ) -> Result<Self, PlayerError> {
        let lib = MpvRenderLibrary::load(candidate)
            .map_err(|err| PlayerError::EngineUnavailable(err.to_string()))?;

        // SAFETY: Pure read-only ABI version query.
        let api_ver = u64::from(unsafe { (lib.fns.client_api_version)() });
        if api_ver < MPV_API_VERSION_MIN {
            return Err(PlayerError::EngineUnavailable(format!(
                "libmpv client API version 0x{api_ver:x} is older than required 0x{MPV_API_VERSION_MIN:x}"
            )));
        }

        // SAFETY: Allocates a fresh independent `mpv_handle`.
        let raw_handle = unsafe { (lib.fns.create)() };
        let Some(handle) = NonNull::new(raw_handle) else {
            return Err(PlayerError::EngineUnavailable(
                "mpv_create returned null handle".to_owned(),
            ));
        };

        // ONLY `vo=libmpv` is mandatory for embedded rendering. All other options are applied
        // best-effort so script-less Windows `libmpv-2.dll` builds (without Lua/`osc`/`ytdl`)
        // initialize reliably.
        if let Err(err) = set_option_raw(&lib, handle, "vo", "libmpv") {
            // SAFETY: Clean up uninitialized handle on mandatory option failure.
            unsafe { (lib.fns.terminate_destroy)(handle.as_ptr()) };
            return Err(err);
        }

        let optional_opts: &[(&str, &str)] = &[
            ("hwdec", "auto-copy"),
            ("hwdec-codecs", "all"),
            ("sws-scaler", "bilinear"),
            ("vd-lavc-threads", "0"),
            ("vd-lavc-fast", "yes"),
            ("vd-lavc-framedrop", "nonref"),
            ("framedrop", "vo"),
            ("video-sync", "audio"),
            ("autosync", "30"),
            ("mc", "0.1"),
            ("initial-audio-sync", "yes"),
            ("hr-seek", "yes"),
            ("hr-seek-framedrop", "yes"),
            ("hr-seek-demuxer-offset", "0.25"),
            ("demuxer-seekable-cache", "yes"),
            ("cache", "yes"),
            ("cache-secs", "120"),
            ("cache-pause-initial", "yes"),
            ("cache-pause-wait", "0.35"),
            ("demuxer-readahead-secs", "45"),
            ("demuxer-max-bytes", "256MiB"),
            ("demuxer-max-back-bytes", "64MiB"),
            ("audio-stream-silence", "yes"),
            (
                "demuxer-lavf-o",
                "reconnect=1,reconnect_streamed=1,reconnect_delay_max=2,multiple_requests=1",
            ),
            ("volume-max", "1000"),
            ("audio-pitch-correction", "yes"),
            ("keep-open", "yes"),
            ("idle", "yes"),
            ("terminal", "no"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("ytdl", "no"),
            ("sub-auto", "no"),
            ("audio-file-auto", "no"),
            ("network-timeout", "10"),
        ];
        for &(k, v) in optional_opts {
            if let Err(err) = set_option_raw(&lib, handle, k, v) {
                log::debug!("libmpv option `{k}={v}` skipped: {err}");
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Err(err) = set_option_raw(&lib, handle, "sub-font-provider", "directwrite") {
                log::debug!("libmpv option `sub-font-provider=directwrite` skipped: {err}");
            }
        }
        if let Some(proxy) = proxy_url.map(str::trim).filter(|p| !p.is_empty())
            && let Err(err) = set_option_raw(&lib, handle, "http-proxy", proxy)
        {
            log::debug!("libmpv option `http-proxy` skipped: {err}");
        }

        // SAFETY: `handle` is freshly created and configured.
        let init_rc = unsafe { (lib.fns.initialize)(handle.as_ptr()) };
        if init_rc < 0 {
            // SAFETY: Clean up failed handle.
            unsafe { (lib.fns.terminate_destroy)(handle.as_ptr()) };
            return Err(PlayerError::EngineUnavailable(format!(
                "mpv_initialize failed with error code {init_rc}"
            )));
        }

        let core = Arc::new(MpvCoreHandle { handle, lib });

        let mut render_ctx_ptr: *mut MpvRenderContext = std::ptr::null_mut();
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: SW_API_TYPE_BYTES.as_ptr().cast::<c_void>().cast_mut(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];

        // SAFETY: `core.handle` is initialized; `params` is terminated with `MPV_RENDER_PARAM_INVALID`
        // and references static NUL-terminated `"sw\0"`.
        let rc = unsafe {
            (core.lib.fns.render_context_create)(
                &raw mut render_ctx_ptr,
                core.handle.as_ptr(),
                params.as_mut_ptr(),
            )
        };
        let Some(render_ctx) = NonNull::new(render_ctx_ptr) else {
            return Err(PlayerError::EngineUnavailable(format!(
                "mpv_render_context_create(sw) failed with error code {rc}"
            )));
        };
        if rc < 0 {
            // SAFETY: Free partially created render context before `core` drops.
            unsafe { (core.lib.fns.render_context_free)(render_ctx.as_ptr()) };
            return Err(PlayerError::EngineUnavailable(format!(
                "mpv_render_context_create(sw) returned error code {rc}"
            )));
        }

        // Reset stop flags before starting the dedicated background render & seek workers.
        if let Ok(mut flags) = signal.wake_lock.lock() {
            flags.stop = false;
            flags.frame_dirty = false;
            flags.force_rerender = false;
        }
        if let Ok(mut seek) = signal.seek_lock.lock() {
            seek.stop = false;
            seek.pending = None;
            seek.last_dispatch = None;
        }

        let callback_ctx = Arc::into_raw(Arc::clone(signal));
        // SAFETY: `render_ctx` is live and `callback_ctx` stays valid until `Drop` joins the
        // worker (which clears the callback and frees `render_ctx`).
        unsafe {
            (core.lib.fns.render_context_set_update_callback)(
                render_ctx.as_ptr(),
                Some(on_mpv_render_update),
                callback_ctx.cast::<c_void>().cast_mut(),
            );
        }

        let worker_core = Arc::clone(&core);
        let worker_signal = Arc::clone(signal);
        let worker_front = Arc::clone(front);
        let owned_ctx = OwnedRenderContext { ptr: render_ctx };

        let worker = thread::Builder::new()
            .name("ecclesiatube-mpv-render".to_owned())
            .spawn(move || {
                render_worker_loop(worker_core, owned_ctx, worker_signal, worker_front);
            })
            .map_err(|err| {
                // SAFETY: Clean up callback and render context if worker thread spawn fails.
                unsafe {
                    (core.lib.fns.render_context_set_update_callback)(
                        render_ctx.as_ptr(),
                        None,
                        std::ptr::null_mut(),
                    );
                    (core.lib.fns.render_context_free)(render_ctx.as_ptr());
                    drop(Arc::from_raw(callback_ctx));
                }
                PlayerError::EngineUnavailable(format!("spawn mpv render worker failed: {err}"))
            })?;

        let seek_core = Arc::clone(&core);
        let seek_signal = Arc::clone(signal);
        let seek_worker = thread::Builder::new()
            .name("ecclesiatube-mpv-seek".to_owned())
            .spawn(move || {
                seek_worker_loop(seek_core, seek_signal);
            })
            .ok();

        log::info!(
            "initialized pure-native libmpv async SW renderer from {} (api 0x{api_ver:x})",
            core.lib.resolved_path.display()
        );

        Ok(Self {
            core,
            signal: Arc::clone(signal),
            callback_ctx,
            worker: Some(worker),
            seek_worker,
        })
    }

    fn set_property_string(&self, name: &str, value: &str) -> Result<(), PlayerError> {
        let name_c = to_cstring(name)?;
        let val_c = to_cstring(value)?;
        // SAFETY: `self.core.handle` is live; both C strings live for the duration of the call.
        let rc = unsafe {
            (self.core.lib.fns.set_property_string)(
                self.core.handle.as_ptr(),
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
            (self.core.lib.fns.set_property)(
                self.core.handle.as_ptr(),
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
            (self.core.lib.fns.set_property)(
                self.core.handle.as_ptr(),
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
            (self.core.lib.fns.set_property)(
                self.core.handle.as_ptr(),
                name_c.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut value).cast::<c_void>(),
            )
        };
        check_mpv_rc(rc, name)
    }

    fn get_property_string(&self, name: &str) -> Option<String> {
        let name_c = CString::new(name).ok()?;
        // SAFETY: Returns mpv-owned string or null; freed below with `mpv_free`.
        let ptr = unsafe {
            (self.core.lib.fns.get_property_string)(self.core.handle.as_ptr(), name_c.as_ptr())
        };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: Non-null NUL-terminated string allocated by libmpv.
        let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        // SAFETY: Allocated by `mpv_get_property_string`.
        unsafe { (self.core.lib.fns.free)(ptr.cast::<c_void>()) };
        Some(s)
    }

    fn get_property_f64(&self, name: &str) -> Option<f64> {
        let name_c = CString::new(name).ok()?;
        let mut out: c_double = 0.0;
        // SAFETY: `out` is a valid stack `c_double` matching `MPV_FORMAT_DOUBLE`.
        let rc = unsafe {
            (self.core.lib.fns.get_property)(
                self.core.handle.as_ptr(),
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
            (self.core.lib.fns.get_property)(
                self.core.handle.as_ptr(),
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
            (self.core.lib.fns.get_property)(
                self.core.handle.as_ptr(),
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
        run_mpv_command(&self.core, args)
    }
}

fn run_mpv_command(core: &MpvCoreHandle, args: &[&str]) -> Result<(), PlayerError> {
    let cstrings: Result<Vec<CString>, PlayerError> = args.iter().map(|a| to_cstring(a)).collect();
    let cstrings = cstrings?;
    let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: `ptrs` is a NULL-terminated array of valid C string pointers owned by `cstrings`,
    // and `core.handle` is thread-safe per `mpv/client.h`.
    let rc = unsafe { (core.lib.fns.command)(core.handle.as_ptr(), ptrs.as_ptr()) };
    check_mpv_rc(rc, args.first().copied().unwrap_or("command"))
}

fn dispatch_mpv_seek(
    core: &MpvCoreHandle,
    target_secs: f64,
    exact: bool,
) -> Result<(), PlayerError> {
    let flags = if exact {
        "absolute+exact"
    } else {
        "absolute+keyframes"
    };
    run_mpv_command(core, &["seek", &format!("{target_secs:.3}"), flags])
}

/// Trailing-edge seek coalescer worker parked on `Condvar` (0.0% idle CPU). Ensures rapid
/// scrubber drags collapse stale intermediate positions while guaranteeing the final target lands.
fn seek_worker_loop(core: Arc<MpvCoreHandle>, signal: Arc<RenderSignalState>) {
    loop {
        let next_job = {
            let Ok(mut state) = signal.seek_lock.lock() else {
                break;
            };
            loop {
                if state.stop {
                    return;
                }
                if let Some((target, exact)) = state.pending {
                    let wait = state
                        .last_dispatch
                        .and_then(|t| SEEK_COALESCE_INTERVAL.checked_sub(t.elapsed()));
                    if let Some(remaining) = wait {
                        let Ok((guard, _)) = signal.seek_cv.wait_timeout(state, remaining) else {
                            return;
                        };
                        state = guard;
                        continue;
                    }
                    state.pending = None;
                    state.last_dispatch = Some(Instant::now());
                    break (target, exact);
                }
                let Ok(guard) = signal.seek_cv.wait(state) else {
                    return;
                };
                state = guard;
            }
        };

        if let Err(err) = dispatch_mpv_seek(&core, next_job.0, next_job.1) {
            log::debug!("coalesced libmpv seek to {:.3} failed: {err}", next_job.0);
        }
        signal.signal_force_rerender();
    }
}

/// Dedicated background render worker loop owning `mpv_render_context` exclusively.
/// Sleeps on `Condvar` with 0.0% CPU while idle/paused; renders into `back_buf` without holding
/// any UI lock, swaps `front` / `back` buffers in < 1 microsecond, and wakes mounted UI surfaces.
fn render_worker_loop(
    core: Arc<MpvCoreHandle>,
    owned_ctx: OwnedRenderContext,
    signal: Arc<RenderSignalState>,
    front: Arc<Mutex<FrontFrameSlot>>,
) {
    let render_ctx = owned_ctx.ptr;
    let mut back_buf: Vec<u8> = Vec::new();
    let mut last_size: (u32, u32) = (0, 0);
    let mut has_rendered_once = false;

    loop {
        let forced = {
            let Ok(guard) = signal.wake_lock.lock() else {
                break;
            };
            let Ok(mut flags) = signal
                .wake_cv
                .wait_while(guard, |f| !f.stop && !f.frame_dirty && !f.force_rerender)
            else {
                break;
            };
            if flags.stop {
                break;
            }
            flags.frame_dirty = false;
            std::mem::take(&mut flags.force_rerender)
        };

        if signal.audio_only.load(Ordering::Acquire) {
            // Drain update flags so libmpv's frame queue never backs up while video is off.
            // SAFETY: Sole owner of `render_ctx` on this thread.
            let _ = unsafe { (core.lib.fns.render_context_update)(render_ctx.as_ptr()) };
            continue;
        }

        let rw = signal.target_width.load(Ordering::Acquire).max(1);
        let rh = signal.target_height.load(Ordering::Acquire).max(1);
        let size_changed = last_size != (rw, rh);

        // SAFETY: Sole owner of `render_ctx` on this thread.
        let update_flags = unsafe { (core.lib.fns.render_context_update)(render_ctx.as_ptr()) };
        let should_render = (update_flags & MPV_RENDER_UPDATE_FRAME) != 0
            || (has_rendered_once && (size_changed || forced));

        if !should_render {
            continue;
        }

        if render_sw_bgra_into(&core.lib, render_ctx, rw, rh, &mut back_buf) {
            last_size = (rw, rh);
            has_rendered_once = true;
            if let Ok(mut slot) = front.lock() {
                std::mem::swap(&mut slot.bgra, &mut back_buf);
                slot.width = rw;
                slot.height = rh;
                slot.has_frame = true;
                slot.generation = slot.generation.wrapping_add(1).max(1);
            }
            signal.wake_ui_surfaces();
        }
    }

    // SAFETY: Clear callback and free `mpv_render_context` BEFORE dropping `core` (`mpv_handle`).
    unsafe {
        (core.lib.fns.render_context_set_update_callback)(
            render_ctx.as_ptr(),
            None,
            std::ptr::null_mut(),
        );
        (core.lib.fns.render_context_free)(render_ctx.as_ptr());
    }
}

fn render_sw_bgra_into(
    lib: &MpvRenderLibrary,
    render_ctx: NonNull<MpvRenderContext>,
    width: u32,
    height: u32,
    buf: &mut Vec<u8>,
) -> bool {
    let Some(stride_usize) = (width as usize).checked_mul(4) else {
        return false;
    };
    let Some(needed) = stride_usize.checked_mul(height as usize) else {
        return false;
    };
    if buf.len() != needed {
        buf.resize(needed, 0);
    }

    let mut size_arr: [c_int; 2] = [width as c_int, height as c_int];
    let mut stride: usize = stride_usize;
    let mut block_for_target: c_int = 0;

    let mut params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_SIZE,
            data: (&raw mut size_arr).cast::<c_void>(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_FORMAT,
            data: SW_PIXEL_FORMAT_BGRA_BYTES
                .as_ptr()
                .cast::<c_void>()
                .cast_mut(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_STRIDE,
            data: (&raw mut stride).cast::<c_void>(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_POINTER,
            data: buf.as_mut_ptr().cast::<c_void>(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: (&raw mut block_for_target).cast::<c_void>(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];

    // SAFETY: `render_ctx` is owned exclusively by the render worker thread, `buf` holds
    // `height * stride` writable bytes, and all `params` pointers remain valid for the call.
    let rc = unsafe { (lib.fns.render_context_render)(render_ctx.as_ptr(), params.as_mut_ptr()) };
    if rc >= 0 {
        // SAFETY: Signals frame swap completion to `libmpv`'s video timing scheduler.
        unsafe { (lib.fns.render_context_report_swap)(render_ctx.as_ptr()) };
        true
    } else {
        log::debug!("mpv_render_context_render(sw {width}x{height}) returned {rc}");
        false
    }
}

fn set_option_raw(
    lib: &MpvRenderLibrary,
    handle: NonNull<MpvHandle>,
    name: &str,
    value: &str,
) -> Result<(), PlayerError> {
    let name_c = to_cstring(name)?;
    let val_c = to_cstring(value)?;
    // SAFETY: `handle` is live; both C strings are valid for the duration of the call.
    let rc =
        unsafe { (lib.fns.set_option_string)(handle.as_ptr(), name_c.as_ptr(), val_c.as_ptr()) };
    check_mpv_rc(rc, name)
}

struct MpvEngineInner {
    session: Option<MpvRenderSession>,
    init_error: Option<String>,
    initialized: bool,
    packs_dir: Option<PathBuf>,
    explicit_libmpv: Option<PathBuf>,
    proxy_url: Option<String>,
    telemetry: NativePlaybackTelemetry,
    base_volume: f32,
    loudness_norm: bool,
    skip_silence: bool,
    audio_delay_ms: i32,
    subtitle_delay_ms: i32,
    subtitle_style: SubtitleStyleSettings,
    caption_font_scale_pct: u16,
    secondary_caption_language: Option<String>,
    hdr_to_sdr: bool,
    audio_device: Option<String>,
    audio_enhancement: AudioEnhancementSettings,
    equalizer: AudioEqualizerSettings,
    video_filters: VideoFilterSettings,
    video_transform: VideoTransformSettings,
    video_shaders: VideoQualityShaderSettings,
    current_captions: Vec<CaptionTrack>,
    pending_captions_attach: bool,
}

/// Thread-safe (`Send + Sync`) pure-native `libmpv` playback & double-buffered async BGRA engine.
pub struct MpvRenderEngine {
    signal: Arc<RenderSignalState>,
    front: Arc<Mutex<FrontFrameSlot>>,
    proxy: Mutex<Option<StreamProxy>>,
    init_lock: Mutex<()>,
    shutting_down: AtomicBool,
    inner: Mutex<MpvEngineInner>,
}

impl std::fmt::Debug for MpvRenderEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MpvRenderEngine")
            .field("available", &self.is_available())
            .field("library_path", &self.library_path())
            .finish()
    }
}

impl MpvRenderEngine {
    /// Creates a shared [`MpvRenderEngine`], discovering and initializing `libmpv` immediately if
    /// present on the system. Never panics when `libmpv` is absent (`is_available()` returns
    /// `false` and `init_error()` reports the diagnostic reason).
    #[must_use]
    pub fn new_shared(
        packs_dir: Option<PathBuf>,
        explicit_libmpv: Option<PathBuf>,
        proxy_url: Option<String>,
    ) -> Arc<Self> {
        let signal = Arc::new(RenderSignalState::new());
        let front = Arc::new(Mutex::new(FrontFrameSlot::default()));
        let (session, init_error) = match MpvRenderSession::open(
            explicit_libmpv.as_deref(),
            packs_dir.as_deref(),
            proxy_url.as_deref(),
            &signal,
            &front,
        ) {
            Ok(sess) => (Some(sess), None),
            Err(err) => {
                log::info!("pure-native libmpv not initialized at startup: {err}");
                (None, Some(err.to_string()))
            }
        };

        let proxy = if session.is_some() {
            StreamProxy::start(proxy_url.as_deref()).ok()
        } else {
            None
        };

        Arc::new(Self {
            signal,
            front,
            proxy: Mutex::new(proxy),
            init_lock: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            inner: Mutex::new(MpvEngineInner {
                session,
                init_error,
                initialized: true,
                packs_dir,
                explicit_libmpv,
                proxy_url,
                telemetry: NativePlaybackTelemetry::default(),
                base_volume: 1.0,
                loudness_norm: false,
                skip_silence: false,
                audio_delay_ms: 0,
                subtitle_delay_ms: 0,
                subtitle_style: SubtitleStyleSettings::default(),
                caption_font_scale_pct: 100,
                secondary_caption_language: None,
                hdr_to_sdr: false,
                audio_device: None,
                audio_enhancement: AudioEnhancementSettings::default(),
                equalizer: AudioEqualizerSettings::default(),
                video_filters: VideoFilterSettings::default(),
                video_transform: VideoTransformSettings::default(),
                video_shaders: VideoQualityShaderSettings::default(),
                current_captions: Vec::new(),
                pending_captions_attach: false,
            }),
        })
    }

    /// Creates a shared [`MpvRenderEngine`] immediately with zero synchronous DLL loading on the
    /// calling thread, warming up `libmpv` asynchronously on a background thread so desktop
    /// cold-start first paint finishes in < 150 ms.
    #[must_use]
    pub fn new_lazy_shared(
        packs_dir: Option<PathBuf>,
        explicit_libmpv: Option<PathBuf>,
        proxy_url: Option<String>,
    ) -> Arc<Self> {
        let engine = Arc::new(Self {
            signal: Arc::new(RenderSignalState::new()),
            front: Arc::new(Mutex::new(FrontFrameSlot::default())),
            proxy: Mutex::new(None),
            init_lock: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            inner: Mutex::new(MpvEngineInner {
                session: None,
                init_error: None,
                initialized: false,
                packs_dir,
                explicit_libmpv,
                proxy_url,
                telemetry: NativePlaybackTelemetry::default(),
                base_volume: 1.0,
                loudness_norm: false,
                skip_silence: false,
                audio_delay_ms: 0,
                subtitle_delay_ms: 0,
                subtitle_style: SubtitleStyleSettings::default(),
                caption_font_scale_pct: 100,
                secondary_caption_language: None,
                hdr_to_sdr: false,
                audio_device: None,
                audio_enhancement: AudioEnhancementSettings::default(),
                equalizer: AudioEqualizerSettings::default(),
                video_filters: VideoFilterSettings::default(),
                video_transform: VideoTransformSettings::default(),
                video_shaders: VideoQualityShaderSettings::default(),
                current_captions: Vec::new(),
                pending_captions_attach: false,
            }),
        });

        let bg = Arc::clone(&engine);
        let _ = thread::Builder::new()
            .name("ecclesiatube-mpv-warmup".to_owned())
            .spawn(move || {
                let _ = bg.ensure_initialized();
            });
        engine
    }

    /// Ensures lazy initialization has completed (no-op once initialized).
    ///
    /// Serializes concurrent initialization attempts without holding the state lock during DLL
    /// loading so UI telemetry reads never stall on cold start.
    ///
    /// # Errors
    /// Returns [`PlayerError::EngineUnavailable`] if no compatible `libmpv` library could be loaded.
    pub fn ensure_initialized(&self) -> Result<(), PlayerError> {
        // Fast path: already initialized.
        {
            let guard = self.lock_inner()?;
            if guard.initialized {
                return if guard.session.is_some() {
                    Ok(())
                } else {
                    Err(PlayerError::EngineUnavailable(
                        guard
                            .init_error
                            .clone()
                            .unwrap_or_else(|| "libmpv runtime is not loaded".to_owned()),
                    ))
                };
            }
        }

        let _init_guard = self
            .init_lock
            .lock()
            .map_err(|_| PlayerError::Internal("mpv init lock poisoned".to_owned()))?;

        let (explicit, packs, proxy_url) = {
            let guard = self.lock_inner()?;
            if guard.initialized {
                return if guard.session.is_some() {
                    Ok(())
                } else {
                    Err(PlayerError::EngineUnavailable(
                        guard
                            .init_error
                            .clone()
                            .unwrap_or_else(|| "libmpv runtime is not loaded".to_owned()),
                    ))
                };
            }
            (
                guard.explicit_libmpv.clone(),
                guard.packs_dir.clone(),
                guard.proxy_url.clone(),
            )
        };

        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PlayerError::EngineUnavailable(
                "mpv render engine is shutting down".to_owned(),
            ));
        }

        let opened = MpvRenderSession::open(
            explicit.as_deref(),
            packs.as_deref(),
            proxy_url.as_deref(),
            &self.signal,
            &self.front,
        );

        let mut guard = self.lock_inner()?;
        if self.shutting_down.load(Ordering::Acquire) {
            drop(opened);
            guard.initialized = true;
            return Err(PlayerError::EngineUnavailable(
                "mpv render engine is shutting down".to_owned(),
            ));
        }

        match opened {
            Ok(session) => {
                apply_persisted_prefs_to_session(&session, &guard);
                guard.session = Some(session);
                guard.init_error = None;
                guard.initialized = true;
                drop(guard);
                let _ = self.ensure_proxy(proxy_url.as_deref());
                Ok(())
            }
            Err(err) => {
                guard.init_error = Some(err.to_string());
                guard.initialized = true;
                Err(err)
            }
        }
    }

    /// Returns `true` when `libmpv` and its async SW render worker are active and ready.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.inner.lock().is_ok_and(|guard| guard.session.is_some())
    }

    /// Returns the resolved `libmpv` shared library path if loaded.
    #[must_use]
    pub fn library_path(&self) -> Option<PathBuf> {
        self.inner.lock().ok().and_then(|guard| {
            guard
                .session
                .as_ref()
                .map(|s| s.core.lib.resolved_path.clone())
        })
    }

    /// Returns the last initialization diagnostic error when `libmpv` is unavailable.
    #[must_use]
    pub fn init_error(&self) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.init_error.clone())
    }

    /// Attempts to load or reload `libmpv` at runtime (for example after the user selects a custom
    /// `libmpv-2.dll` path or installs the runtime pack) without restarting the application.
    ///
    /// # Errors
    /// Returns [`PlayerError::EngineUnavailable`] if no compatible `libmpv` library can be loaded.
    pub fn reload_runtime(
        &self,
        explicit_libmpv: Option<PathBuf>,
        packs_dir: Option<PathBuf>,
    ) -> Result<PathBuf, PlayerError> {
        let _init_guard = self
            .init_lock
            .lock()
            .map_err(|_| PlayerError::Internal("mpv init lock poisoned".to_owned()))?;

        let (explicit, packs, proxy_url) = {
            let mut guard = self.lock_inner()?;
            if explicit_libmpv.is_some() {
                guard.explicit_libmpv = explicit_libmpv;
            }
            if packs_dir.is_some() {
                guard.packs_dir = packs_dir;
            }
            // Drop any old session cleanly before opening the replacement.
            guard.session = None;
            guard.initialized = true;
            (
                guard.explicit_libmpv.clone(),
                guard.packs_dir.clone(),
                guard.proxy_url.clone(),
            )
        };
        if let Ok(mut slot) = self.front.lock() {
            slot.has_frame = false;
        }

        let opened = MpvRenderSession::open(
            explicit.as_deref(),
            packs.as_deref(),
            proxy_url.as_deref(),
            &self.signal,
            &self.front,
        );

        let mut guard = self.lock_inner()?;
        match opened {
            Ok(session) => {
                let resolved = session.core.lib.resolved_path.clone();
                apply_persisted_prefs_to_session(&session, &guard);
                guard.session = Some(session);
                guard.init_error = None;
                drop(guard);
                self.ensure_proxy(proxy_url.as_deref())?;
                Ok(resolved)
            }
            Err(err) => {
                guard.init_error = Some(err.to_string());
                Err(err)
            }
        }
    }

    /// Registers a UI invalidation waker called whenever the background render worker swaps a new
    /// BGRA frame into the front buffer. Pass the returned ID to [`Self::unregister_frame_waker`]
    /// and [`Self::render_and_borrow_frame_for_surface`].
    #[must_use]
    pub fn register_frame_waker(&self, waker: FrameWaker) -> u64 {
        let id = self.signal.next_waker_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut list) = self.signal.wakers.lock() {
            list.push(SurfaceRegistration {
                id,
                waker,
                size: None,
            });
        }
        id
    }

    /// Removes a previously registered frame waker and recomputes the active render target size
    /// across any remaining mounted video surfaces (for example when Watch unmounts while PiP stays
    /// open).
    pub fn unregister_frame_waker(&self, waker_id: u64) {
        self.signal.remove_surface(waker_id);
    }

    /// Non-blocking UI-thread frame borrow for Direct2D `NativeComponent::draw`.
    ///
    /// Updates the desired bounded render size atomically (waking the background render worker if
    /// dimensions changed) and borrows the ready double-buffered front BGRA frame for `< 0.3 ms`
    /// GPU upload (`CopyFromMemory`) without ever running `mpv_render_context_render` on the UI
    /// thread or contending with playback control locks.
    pub fn render_and_borrow_frame<R>(
        &self,
        target_width: u32,
        target_height: u32,
        draw: impl FnOnce(Option<&VideoFrameRef<'_>>) -> R,
    ) -> R {
        if self.signal.audio_only.load(Ordering::Acquire) {
            return draw(None);
        }

        let (rw, rh) = compute_sw_render_dimensions(target_width, target_height);
        self.signal.apply_target_size(rw, rh);
        self.borrow_front_frame(draw)
    }

    /// Multi-surface-aware variant of [`Self::render_and_borrow_frame`] keyed by the surface's
    /// registration `surface_id` returned from [`Self::register_frame_waker`].
    ///
    /// Tracks each mounted surface's requested dimensions independently and renders at the largest
    /// active surface's bounded resolution, preventing resize ping-pong when both the main Watch
    /// stage and a smaller resizable floating PiP window render simultaneously.
    pub fn render_and_borrow_frame_for_surface<R>(
        &self,
        surface_id: u64,
        target_width: u32,
        target_height: u32,
        draw: impl FnOnce(Option<&VideoFrameRef<'_>>) -> R,
    ) -> R {
        if self.signal.audio_only.load(Ordering::Acquire) {
            return draw(None);
        }

        let (rw, rh) = compute_sw_render_dimensions(target_width, target_height);
        self.signal.update_surface_size(surface_id, rw, rh);
        self.borrow_front_frame(draw)
    }

    fn borrow_front_frame<R>(&self, draw: impl FnOnce(Option<&VideoFrameRef<'_>>) -> R) -> R {
        let Ok(slot) = self.front.lock() else {
            return draw(None);
        };
        if slot.has_frame && slot.width > 0 && slot.height > 0 {
            let expected = (slot.width as usize)
                .saturating_mul(slot.height as usize)
                .saturating_mul(4);
            if slot.bgra.len() == expected {
                let view = VideoFrameRef {
                    width: slot.width,
                    height: slot.height,
                    stride: slot.width * 4,
                    bgra: &slot.bgra,
                    generation: slot.generation,
                };
                return draw(Some(&view));
            }
        }
        draw(None)
    }

    /// Returns a cloned copy of the latest rendered BGRA video frame, if available.
    #[must_use]
    pub fn capture_frame_bgra(&self) -> Option<CapturedFrame> {
        let slot = self.front.lock().ok()?;
        if !slot.has_frame || slot.width == 0 || slot.height == 0 {
            return None;
        }
        Some(CapturedFrame {
            width: slot.width,
            height: slot.height,
            pixels: slot.bgra.clone(),
        })
    }

    /// Returns a cloned copy of the latest rendered video frame converted to opaque RGBA bytes.
    #[must_use]
    pub fn capture_frame_rgba(&self) -> Option<CapturedFrame> {
        let slot = self.front.lock().ok()?;
        if !slot.has_frame || slot.width == 0 || slot.height == 0 {
            return None;
        }
        let mut rgba = vec![0u8; slot.bgra.len()];
        let (src_pixels, _) = slot.bgra.as_chunks::<4>();
        let (dst_pixels, _) = rgba.as_chunks_mut::<4>();
        for (src, dst) in src_pixels.iter().zip(dst_pixels.iter_mut()) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
        Some(CapturedFrame {
            width: slot.width,
            height: slot.height,
            pixels: rgba,
        })
    }

    /// Encodes the latest rendered BGRA video frame directly to PNG bytes (0ms native screenshot).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if no video frame has been rendered yet or PNG encoding fails.
    pub fn capture_frame_png(&self) -> Result<Vec<u8>, PlayerError> {
        self.capture_frame_encoded(ScreenshotFormat::Png, 95)
    }

    /// Encodes the latest rendered BGRA video frame in the requested [`ScreenshotFormat`]
    /// (`Png`, `Jpeg` with `quality` `1..=100`, or lossless `Webp`).
    ///
    /// # Errors
    /// Returns [`PlayerError::Internal`] if no video frame is available or image encoding fails.
    pub fn capture_frame_encoded(
        &self,
        format: ScreenshotFormat,
        quality: u8,
    ) -> Result<Vec<u8>, PlayerError> {
        let slot = self
            .front
            .lock()
            .map_err(|_| PlayerError::Internal("front frame lock poisoned".to_owned()))?;
        if !slot.has_frame || slot.width == 0 || slot.height == 0 {
            return Err(PlayerError::Internal(
                "no rendered video frame available for screenshot".to_owned(),
            ));
        }
        encode_bgra_frame(slot.width, slot.height, &slot.bgra, format, quality)
    }

    /// Updates the outbound HTTP/SOCKS5h proxy URL for both `libmpv` and the loopback
    /// [`StreamProxy`], immediately restarting the proxy transport so active/future streams honor
    /// the new Tor or VPN proxy configuration.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the proxy URL is invalid or the proxy fails to restart.
    pub fn update_proxy_url(&self, proxy_url: Option<String>) -> Result<(), PlayerError> {
        let normalized = proxy_url
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty());

        {
            let mut guard = self.lock_inner()?;
            guard.proxy_url = normalized.clone();
            if let Some(sess) = guard.session.as_ref() {
                let _ = sess.set_property_string("http-proxy", normalized.as_deref().unwrap_or(""));
            }
        }

        let mut proxy_guard = self
            .proxy
            .lock()
            .map_err(|_| PlayerError::Internal("stream proxy lock poisoned".to_owned()))?;
        if let Some(old_proxy) = proxy_guard.take() {
            old_proxy.shutdown();
        }
        let fresh = StreamProxy::start(normalized.as_deref())
            .map_err(|err| PlayerError::InvalidParameter(err.to_string()))?;
        *proxy_guard = Some(fresh);
        Ok(())
    }

    /// Loads a local downloaded video or audio file directly in `libmpv` for offline playback,
    /// applying all active [`PlayerSettings`], enhancements, and matching sidecar `.vtt`/`.srt`
    /// subtitles if present beside `path`.
    ///
    /// # Errors
    /// Returns [`PlayerError::LoadFailed`] if `path` does not exist or [`PlayerError`] on engine
    /// initialization or command failure.
    pub fn load_local_file(
        &self,
        path: &Path,
        start_secs: f64,
        settings: &PlayerSettings,
        audio_only: bool,
        looping: bool,
    ) -> Result<(), PlayerError> {
        if !path.is_file() {
            return Err(PlayerError::LoadFailed(format!(
                "local media file not found: {}",
                path.display()
            )));
        }
        let Some(path_str) = path.to_str() else {
            return Err(PlayerError::InvalidParameter(
                "local media path must be valid UTF-8".to_owned(),
            ));
        };

        self.ensure_initialized()?;

        if let Ok(proxy_guard) = self.proxy.lock()
            && let Some(proxy) = proxy_guard.as_ref()
        {
            proxy.reset_session();
        }

        let autoplay = settings.autoplay_videos
            && !matches!(
                settings.enhancements.autoplay_policy,
                AutoplayPolicy::PreventAutoplay
            );

        // Discover matching local sidecar captions (`video.vtt`, `video.srt`).
        let mut sidecar_captions = Vec::new();
        for ext in ["vtt", "srt"] {
            let sidecar = path.with_extension(ext);
            if sidecar.is_file()
                && let Some(sidecar_str) = sidecar.to_str()
            {
                sidecar_captions.push(CaptionTrack {
                    language_code: "local".to_owned(),
                    label: format!("Local ({})", ext.to_ascii_uppercase()),
                    url: sidecar_str.to_owned(),
                    is_auto_generated: false,
                });
            }
        }

        let mut guard = self.lock_inner()?;
        let skip_silence = guard.skip_silence;
        let audio_delay_ms = guard.audio_delay_ms;
        let hdr_to_sdr = guard.hdr_to_sdr;
        let audio_device = guard.audio_device.clone();
        let sess = require_session(&guard)?;

        let safe_start = if start_secs.is_finite() && start_secs > 0.0 {
            start_secs
        } else {
            0.0
        };
        if safe_start > 0.0 {
            let _ = sess.set_property_string("start", &format!("{safe_start:.3}"));
        } else {
            let _ = sess.set_property_string("start", "none");
        }

        self.signal.audio_only.store(audio_only, Ordering::Release);
        let _ = sess.set_property_string("vid", if audio_only { "no" } else { "auto" });
        let _ = sess.set_property_string("loop-file", if looping { "inf" } else { "no" });
        let _ = sess.set_property_flag("pause", !autoplay);
        let _ = sess.set_property_string(
            "audio-pitch-correction",
            if settings.preserve_audio_pitch {
                "yes"
            } else {
                "no"
            },
        );
        let rate = clamp_finite(
            settings.default_playback_rate,
            MIN_PLAYBACK_RATE,
            MAX_PLAYBACK_RATE,
            1.0,
        );
        let _ = sess.set_property_f64("speed", f64::from(rate));

        let base_vol = clamp_finite(settings.default_volume, 0.0, 1.0, 1.0);
        let audio_enh = settings.enhancements.audio;
        let equalizer = settings.enhancements.equalizer;
        let shaders = settings.enhancements.shaders.clone();
        let loudness = settings.loudness_normalization;
        let af =
            build_mpv_audio_filter_chain_with_eq(audio_enh, &equalizer, loudness, skip_silence);
        let _ = sess.set_property_string("af", &af);
        let boost = if audio_enh.boost_enabled {
            clamp_finite(
                audio_enh.volume_boost,
                MIN_VOLUME_BOOST,
                MAX_VOLUME_BOOST,
                1.0,
            )
        } else {
            1.0
        };
        let eff_vol = (base_vol * boost).clamp(0.0, MAX_VOLUME_BOOST);
        let _ = sess.set_property_f64("volume", f64::from(eff_vol) * 100.0);

        let subtitle_style = settings.subtitle_style.clone();
        let cap_scale = settings.caption_font_scale_percent.clamp(50, 300);
        let sub_delay_ms = settings.subtitle_delay_ms.clamp(-10_000, 10_000);
        let secondary_lang = settings
            .secondary_caption_language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let _ = apply_filters_transform_and_shaders(
            sess,
            &settings.enhancements.filters,
            &settings.enhancements.transform,
            &shaders,
        );
        apply_audio_and_caption_prefs(
            sess,
            &RuntimeAudioCaptionPrefs {
                audio_delay_ms,
                subtitle_style: &subtitle_style,
                caption_font_scale_pct: cap_scale,
                subtitle_delay_ms: sub_delay_ms,
                hdr_to_sdr,
                shaders: &shaders,
                audio_device: audio_device.as_deref(),
            },
        );
        let _ = sess.set_property_flag("sub-visibility", settings.captions_by_default);
        if secondary_lang.is_none() {
            let _ = sess.set_property_flag("secondary-sub-visibility", false);
            let _ = sess.set_property_string("secondary-sid", "no");
        }
        let _ = sess.run_command(&["change-list", "audio-files", "clr", ""]);
        let _ = sess.run_command(&["change-list", "sub-files", "clr", ""]);

        self.signal.clear_pending_seek();
        sess.run_command(&["loadfile", path_str, "replace"])?;

        guard.base_volume = base_vol;
        guard.loudness_norm = loudness;
        guard.audio_enhancement = audio_enh;
        guard.equalizer = equalizer;
        guard.video_filters = settings.enhancements.filters.clone();
        guard.video_transform = settings.enhancements.transform;
        guard.video_shaders = shaders;
        guard.subtitle_style = subtitle_style;
        guard.caption_font_scale_pct = cap_scale;
        guard.subtitle_delay_ms = sub_delay_ms;
        guard.secondary_caption_language = secondary_lang;
        guard.pending_captions_attach = !sidecar_captions.is_empty();
        guard.current_captions = sidecar_captions;
        guard.telemetry = NativePlaybackTelemetry {
            state: if autoplay {
                PlaybackState::Buffering
            } else {
                PlaybackState::Paused
            },
            position_secs: safe_start,
            duration_secs: None,
            buffered_secs: safe_start,
            volume: base_vol,
            volume_boost: boost,
            muted: false,
            playback_rate: rate,
            looping,
            audio_only,
            ..NativePlaybackTelemetry::default()
        };
        drop(guard);

        if let Ok(mut slot) = self.front.lock() {
            slot.has_frame = false;
        }
        self.signal.wake_ui_surfaces();
        self.signal.signal_frame_dirty();
        Ok(())
    }

    /// Writes a screenshot of the current frame to `output_path` via `libmpv` `screenshot-to-file`.
    ///
    /// # Errors
    /// Returns [`PlayerError::EngineUnavailable`], [`PlayerError::InvalidParameter`], or
    /// [`PlayerError::Internal`] on failure.
    pub fn screenshot_to_file(&self, output_path: &Path) -> Result<(), PlayerError> {
        let Some(path_str) = output_path.to_str() else {
            return Err(PlayerError::InvalidParameter(
                "screenshot output path must be valid UTF-8".to_owned(),
            ));
        };
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.run_command(&["screenshot-to-file", path_str, "subtitles"])
    }

    /// Loads `manifest` into `libmpv`, routing HTTP(S) video and separate audio streams through
    /// the bounded-range loopback [`StreamProxy`] while applying all active [`PlayerSettings`]
    /// and Player Enhancement Suite parameters.
    ///
    /// # Errors
    /// Returns [`PlayerError::EngineUnavailable`] if `libmpv` is missing or
    /// [`PlayerError::LoadFailed`] if `manifest` contains no playable stream.
    pub fn load_manifest(
        &self,
        manifest: &StreamManifest,
        settings: &PlayerSettings,
        start_secs: f64,
        audio_only: bool,
        looping: bool,
    ) -> Result<(), PlayerError> {
        let autoplay = settings.autoplay_videos
            && !matches!(
                settings.enhancements.autoplay_policy,
                AutoplayPolicy::PreventAutoplay
            );
        self.load_manifest_with_autoplay(
            manifest, settings, start_secs, audio_only, looping, autoplay,
        )
    }

    /// Loads `manifest` with an explicit `autoplay` override (for example keeping background tabs
    /// paused under [`AutoplayPolicy::PauseInBackgroundTabs`]).
    ///
    /// # Errors
    /// Returns [`PlayerError::EngineUnavailable`] if `libmpv` is missing or
    /// [`PlayerError::LoadFailed`] if `manifest` contains no playable stream.
    pub fn load_manifest_with_autoplay(
        &self,
        manifest: &StreamManifest,
        settings: &PlayerSettings,
        start_secs: f64,
        audio_only: bool,
        looping: bool,
        autoplay: bool,
    ) -> Result<(), PlayerError> {
        self.ensure_initialized()?;

        let format_mode = if audio_only {
            StreamFormatMode::AudioOnly
        } else {
            settings.format_mode
        };
        let selected = select_media_streams_with_prefs(
            manifest,
            settings.default_quality,
            format_mode,
            settings.default_audio_language.as_deref(),
            settings.enhancements.preferred_codec,
            settings.enhancements.disable_high_framerate,
        )
        .ok_or_else(|| {
            PlayerError::LoadFailed(format!(
                "manifest for {} contains no playable streams",
                manifest.video_id
            ))
        })?;

        let proxy_url_cfg = self.inner.lock().ok().and_then(|g| g.proxy_url.clone());
        self.ensure_proxy(proxy_url_cfg.as_deref())?;

        // Reset prior stream tokens immediately so previous video's HTTP range transfers stop.
        let (effective_primary, effective_audio) = {
            let proxy_guard = self
                .proxy
                .lock()
                .map_err(|_| PlayerError::Internal("stream proxy mutex poisoned".to_owned()))?;
            let Some(proxy) = proxy_guard.as_ref() else {
                return Err(PlayerError::Internal("stream proxy unavailable".to_owned()));
            };
            proxy.reset_session();

            let primary = if !selected.is_hls && is_http_url(selected.primary_url) {
                let mime = selected
                    .video
                    .map(|v| v.mime_type.clone())
                    .or_else(|| selected.audio.map(|a| a.mime_type.clone()));
                let local = proxy.register_stream(
                    selected.primary_url.to_owned(),
                    manifest.stream_user_agent.clone(),
                    mime,
                );
                proxy.prewarm_stream_header(&local);
                local
            } else {
                selected.primary_url.to_owned()
            };

            let audio = selected.separate_audio_url.map(|url| {
                if is_http_url(url) {
                    let local = proxy.register_stream(
                        url.to_owned(),
                        manifest.stream_user_agent.clone(),
                        selected.audio.map(|a| a.mime_type.clone()),
                    );
                    proxy.prewarm_stream_header(&local);
                    local
                } else {
                    url.to_owned()
                }
            });

            (primary, audio)
        };

        let mut guard = self.lock_inner()?;
        let skip_silence = guard.skip_silence;
        let audio_delay_ms = guard.audio_delay_ms;
        let hdr_to_sdr = guard.hdr_to_sdr;
        let audio_device = guard.audio_device.clone();
        let sess = require_session(&guard)?;

        if let Some(ref ua) = manifest.stream_user_agent {
            let _ = sess.set_property_string("user-agent", ua);
        }

        let safe_start = if start_secs.is_finite() && start_secs > 0.0 {
            start_secs
        } else {
            0.0
        };
        if safe_start > 0.0 {
            let _ = sess.set_property_string("start", &format!("{safe_start:.3}"));
        } else {
            let _ = sess.set_property_string("start", "none");
        }

        self.signal.audio_only.store(audio_only, Ordering::Release);
        let _ = sess.set_property_string("vid", if audio_only { "no" } else { "auto" });
        let _ = sess.set_property_string("loop-file", if looping { "inf" } else { "no" });
        let _ = sess.set_property_flag("pause", !autoplay);
        let _ = sess.set_property_string(
            "audio-pitch-correction",
            if settings.preserve_audio_pitch {
                "yes"
            } else {
                "no"
            },
        );
        let rate = clamp_finite(
            settings.default_playback_rate,
            MIN_PLAYBACK_RATE,
            MAX_PLAYBACK_RATE,
            1.0,
        );
        let _ = sess.set_property_f64("speed", f64::from(rate));

        let base_vol = clamp_finite(settings.default_volume, 0.0, 1.0, 1.0);
        let audio_enh = settings.enhancements.audio;
        let equalizer = settings.enhancements.equalizer;
        let shaders = settings.enhancements.shaders.clone();
        let loudness = settings.loudness_normalization;
        let af =
            build_mpv_audio_filter_chain_with_eq(audio_enh, &equalizer, loudness, skip_silence);
        let _ = sess.set_property_string("af", &af);
        let boost = if audio_enh.boost_enabled {
            clamp_finite(
                audio_enh.volume_boost,
                MIN_VOLUME_BOOST,
                MAX_VOLUME_BOOST,
                1.0,
            )
        } else {
            1.0
        };
        let eff_vol = (base_vol * boost).clamp(0.0, MAX_VOLUME_BOOST);
        let _ = sess.set_property_f64("volume", f64::from(eff_vol) * 100.0);

        let subtitle_style = settings.subtitle_style.clone();
        let cap_scale = settings.caption_font_scale_percent.clamp(50, 300);
        let sub_delay_ms = settings.subtitle_delay_ms.clamp(-10_000, 10_000);
        let secondary_lang = settings
            .secondary_caption_language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let _ = apply_filters_transform_and_shaders(
            sess,
            &settings.enhancements.filters,
            &settings.enhancements.transform,
            &shaders,
        );
        apply_audio_and_caption_prefs(
            sess,
            &RuntimeAudioCaptionPrefs {
                audio_delay_ms,
                subtitle_style: &subtitle_style,
                caption_font_scale_pct: cap_scale,
                subtitle_delay_ms: sub_delay_ms,
                hdr_to_sdr,
                shaders: &shaders,
                audio_device: audio_device.as_deref(),
            },
        );
        let _ = sess.set_property_flag("sub-visibility", settings.captions_by_default);
        if secondary_lang.is_none() {
            let _ = sess.set_property_flag("secondary-sub-visibility", false);
            let _ = sess.set_property_string("secondary-sid", "no");
        }

        if let Some(ref audio_url) = effective_audio {
            sess.run_command(&["change-list", "audio-files", "set", audio_url])?;
        } else {
            let _ = sess.run_command(&["change-list", "audio-files", "clr", ""]);
        }
        let _ = sess.run_command(&["change-list", "sub-files", "clr", ""]);

        self.signal.clear_pending_seek();
        sess.run_command(&["loadfile", &effective_primary, "replace"])?;

        guard.base_volume = base_vol;
        guard.loudness_norm = loudness;
        guard.audio_enhancement = audio_enh;
        guard.equalizer = equalizer;
        guard.video_filters = settings.enhancements.filters.clone();
        guard.video_transform = settings.enhancements.transform;
        guard.video_shaders = shaders;
        guard.subtitle_style = subtitle_style;
        guard.caption_font_scale_pct = cap_scale;
        guard.subtitle_delay_ms = sub_delay_ms;
        guard.secondary_caption_language = secondary_lang;
        guard.current_captions = manifest.captions.clone();
        guard.pending_captions_attach = !manifest.captions.is_empty();
        guard.telemetry = NativePlaybackTelemetry {
            state: if autoplay {
                PlaybackState::Buffering
            } else {
                PlaybackState::Paused
            },
            position_secs: safe_start,
            duration_secs: None,
            buffered_secs: safe_start,
            volume: base_vol,
            volume_boost: boost,
            muted: false,
            playback_rate: rate,
            looping,
            audio_only,
            ..NativePlaybackTelemetry::default()
        };
        drop(guard);

        if let Ok(mut slot) = self.front.lock() {
            slot.has_frame = false;
        }
        self.signal.wake_ui_surfaces();
        self.signal.signal_frame_dirty();
        Ok(())
    }

    /// Starts or resumes playback.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the command.
    pub fn play(&self) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_flag("pause", false)?;
        guard.telemetry.state = PlaybackState::Playing;
        Ok(())
    }

    /// Pauses playback.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the command.
    pub fn pause(&self) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_flag("pause", true)?;
        guard.telemetry.state = PlaybackState::Paused;
        Ok(())
    }

    /// Stops playback and resets local stream proxy sessions.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the command.
    pub fn stop(&self) -> Result<(), PlayerError> {
        if let Ok(proxy_guard) = self.proxy.lock()
            && let Some(proxy) = proxy_guard.as_ref()
        {
            proxy.reset_session();
        }
        self.signal.clear_pending_seek();
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.run_command(&["stop"])?;
        guard.telemetry.state = PlaybackState::Idle;
        guard.telemetry.position_secs = 0.0;
        guard.telemetry.buffered_secs = 0.0;
        drop(guard);
        if let Ok(mut slot) = self.front.lock() {
            slot.has_frame = false;
        }
        self.signal.wake_ui_surfaces();
        Ok(())
    }

    /// Toggles between playing and paused, returning `true` if playback is now active.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn toggle_play_pause(&self) -> Result<bool, PlayerError> {
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        let currently_paused = sess
            .get_property_flag("pause")
            .unwrap_or(!matches!(guard.telemetry.state, PlaybackState::Playing));
        let next_paused = !currently_paused;
        sess.set_property_flag("pause", next_paused)?;
        guard.telemetry.state = if next_paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        };
        Ok(!next_paused)
    }

    /// Performs an instant keyframe seek (`absolute+keyframes`) to `position_secs`.
    ///
    /// Dispatches immediately in 0 ms on the leading edge (single click) and coalesces rapid
    /// scrubber drags within 40 ms so `libmpv` never queues stale intermediate seeks, immediately
    /// waking the background render worker so paused frames repaint on the very next vsync.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the seek.
    pub fn seek(&self, position_secs: f64) -> Result<(), PlayerError> {
        self.seek_fast(position_secs)
    }

    /// Alias for [`Self::seek`]: ultra-fast keyframe seek (`absolute+keyframes`) with drag
    /// coalescing and immediate frame wakeup.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the seek.
    pub fn seek_fast(&self, position_secs: f64) -> Result<(), PlayerError> {
        let target = if position_secs.is_finite() && position_secs >= 0.0 {
            position_secs
        } else {
            0.0
        };
        let (core, has_coalescer) = {
            let mut guard = self.lock_inner()?;
            let sess = require_session(&guard)?;
            let core = Arc::clone(&sess.core);
            let has_coalescer = sess.seek_worker.is_some();
            guard.telemetry.position_secs = target;
            (core, has_coalescer)
        };

        let dispatch_now = if !has_coalescer {
            true
        } else if let Ok(mut state) = self.signal.seek_lock.lock() {
            let ready = state
                .last_dispatch
                .is_none_or(|t| t.elapsed() >= SEEK_COALESCE_INTERVAL);
            if ready {
                state.pending = None;
                state.last_dispatch = Some(Instant::now());
                true
            } else {
                state.pending = Some((target, false));
                self.signal.seek_cv.notify_one();
                false
            }
        } else {
            true
        };

        if dispatch_now {
            dispatch_mpv_seek(&core, target, false)?;
            self.signal.signal_force_rerender();
        }
        Ok(())
    }

    /// Performs a frame-accurate exact seek (`absolute+exact`) for single-frame stepping or
    /// precision A-B loop inspection, cancelling any pending coalesced fast seek.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the seek.
    pub fn seek_exact(&self, position_secs: f64) -> Result<(), PlayerError> {
        let target = if position_secs.is_finite() && position_secs >= 0.0 {
            position_secs
        } else {
            0.0
        };
        let core = {
            let mut guard = self.lock_inner()?;
            let sess = require_session(&guard)?;
            let core = Arc::clone(&sess.core);
            guard.telemetry.position_secs = target;
            core
        };
        if let Ok(mut state) = self.signal.seek_lock.lock() {
            state.pending = None;
            state.last_dispatch = Some(Instant::now());
        }
        dispatch_mpv_seek(&core, target, true)?;
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Updates playback speed within `0.07x..=16.0x`.
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if `rate` is non-finite or out of bounds.
    pub fn set_rate(&self, rate: f32) -> Result<(), PlayerError> {
        if !rate.is_finite() || !(MIN_PLAYBACK_RATE..=MAX_PLAYBACK_RATE).contains(&rate) {
            return Err(PlayerError::InvalidParameter(format!(
                "playback rate must be within {MIN_PLAYBACK_RATE}..={MAX_PLAYBACK_RATE}, got {rate}"
            )));
        }
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_f64("speed", f64::from(rate))?;
        guard.telemetry.playback_rate = rate;
        Ok(())
    }

    /// Toggles audio pitch preservation during non-`1.0x` playback speeds.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn set_pitch_correction(&self, preserve_pitch: bool) -> Result<(), PlayerError> {
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_string(
            "audio-pitch-correction",
            if preserve_pitch { "yes" } else { "no" },
        )
    }

    /// Updates base linear volume (`0.0..=1.0`), preserving active volume boost.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn set_volume(&self, volume: f32) -> Result<(), PlayerError> {
        let base = clamp_finite(volume, 0.0, 1.0, 1.0);
        let mut guard = self.lock_inner()?;
        let boost = if guard.audio_enhancement.boost_enabled {
            clamp_finite(
                guard.audio_enhancement.volume_boost,
                MIN_VOLUME_BOOST,
                MAX_VOLUME_BOOST,
                1.0,
            )
        } else {
            1.0
        };
        let eff = (base * boost).clamp(0.0, MAX_VOLUME_BOOST);
        let sess = require_session(&guard)?;
        sess.set_property_f64("volume", f64::from(eff) * 100.0)?;
        guard.base_volume = base;
        guard.telemetry.volume = base;
        guard.telemetry.volume_boost = boost;
        Ok(())
    }

    /// Updates base volume (`0.0..=1.0`), volume boost (`1.0..=10.0`), low-shelf bass boost
    /// (`0.0..=12.0 dB`), and anti-clipping peak limiter together in one atomic step.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the audio update.
    pub fn set_volume_and_boost(
        &self,
        volume: f32,
        boost: f32,
        bass_db: f32,
        limiter: bool,
    ) -> Result<(), PlayerError> {
        let base = clamp_finite(volume, 0.0, 1.0, 1.0);
        let clamped_boost = clamp_finite(boost, MIN_VOLUME_BOOST, MAX_VOLUME_BOOST, 1.0);
        let clamped_bass = clamp_finite(bass_db, 0.0, 12.0, 0.0);
        let audio = AudioEnhancementSettings {
            boost_enabled: clamped_boost > 1.005 || clamped_bass > 0.05,
            volume_boost: clamped_boost,
            bass_boost_db: clamped_bass,
            compressor_limiter: limiter,
        };
        let mut guard = self.lock_inner()?;
        let loudness = guard.loudness_norm;
        let skip_silence = guard.skip_silence;
        let equalizer = guard.equalizer;
        let af = build_mpv_audio_filter_chain_with_eq(audio, &equalizer, loudness, skip_silence);
        let eff = (base * clamped_boost).clamp(0.0, MAX_VOLUME_BOOST);
        let sess = require_session(&guard)?;
        let _ = sess.set_property_string("af", &af);
        sess.set_property_f64("volume", f64::from(eff) * 100.0)?;
        guard.base_volume = base;
        guard.audio_enhancement = audio;
        guard.telemetry.volume = base;
        guard.telemetry.volume_boost = clamped_boost;
        Ok(())
    }

    /// Applies an [`AudioEnhancementSettings`] snapshot while keeping current base volume,
    /// equalizer, loudness normalization, and silence skipping intact.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the audio update.
    pub fn set_audio_enhancement(
        &self,
        audio: &AudioEnhancementSettings,
    ) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let loudness = guard.loudness_norm;
        let skip_silence = guard.skip_silence;
        let equalizer = guard.equalizer;
        let af = build_mpv_audio_filter_chain_with_eq(*audio, &equalizer, loudness, skip_silence);
        let boost = if audio.boost_enabled {
            clamp_finite(audio.volume_boost, MIN_VOLUME_BOOST, MAX_VOLUME_BOOST, 1.0)
        } else {
            1.0
        };
        let eff = (guard.base_volume * boost).clamp(0.0, MAX_VOLUME_BOOST);
        let sess = require_session(&guard)?;
        let _ = sess.set_property_string("af", &af);
        sess.set_property_f64("volume", f64::from(eff) * 100.0)?;
        guard.audio_enhancement = *audio;
        guard.telemetry.volume_boost = boost;
        Ok(())
    }

    /// Applies 10-band parametric equalizer and stereo-to-mono downmix settings while preserving
    /// active bass boost, loudness normalization, silence skipping, and limiter filters.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the active `libmpv` session rejects the filter update.
    pub fn set_audio_equalizer(
        &self,
        equalizer: &AudioEqualizerSettings,
    ) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        guard.equalizer = *equalizer;
        let af = build_mpv_audio_filter_chain_with_eq(
            guard.audio_enhancement,
            equalizer,
            guard.loudness_norm,
            guard.skip_silence,
        );
        if let Some(sess) = guard.session.as_ref() {
            sess.set_property_string("af", &af)?;
        }
        Ok(())
    }

    /// Enables or disables dynamic audio loudness normalization (`dynaudnorm`).
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the filter update.
    pub fn set_loudness_normalization(&self, enabled: bool) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let af = build_mpv_audio_filter_chain_with_eq(
            guard.audio_enhancement,
            &guard.equalizer,
            enabled,
            guard.skip_silence,
        );
        let sess = require_session(&guard)?;
        sess.set_property_string("af", &af)?;
        guard.loudness_norm = enabled;
        Ok(())
    }

    /// Sets real-time A/V audio sync offset in milliseconds (`-10000..=10000` ms).
    ///
    /// Stored persistently across video loads and applied immediately when `libmpv` is active.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the active `libmpv` session rejects the property update.
    pub fn set_audio_delay_ms(&self, delay_ms: i32) -> Result<(), PlayerError> {
        let clamped = delay_ms.clamp(-10_000, 10_000);
        let mut guard = self.lock_inner()?;
        guard.audio_delay_ms = clamped;
        if let Some(sess) = guard.session.as_ref() {
            sess.set_property_f64("audio-delay", f64::from(clamped) / 1000.0)?;
        }
        Ok(())
    }

    /// Enables or disables automatic silence skipping (`lavfi=[silenceremove=...]`) while
    /// preserving any active bass boost, equalizer, mono downmix, loudness normalization, and
    /// limiter filters.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the active `libmpv` session rejects the filter update.
    pub fn set_skip_silence(&self, enabled: bool) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        guard.skip_silence = enabled;
        let af = build_mpv_audio_filter_chain_with_eq(
            guard.audio_enhancement,
            &guard.equalizer,
            guard.loudness_norm,
            enabled,
        );
        if let Some(sess) = guard.session.as_ref() {
            sess.set_property_string("af", &af)?;
        }
        Ok(())
    }

    /// Updates rendered subtitle font scale (`50..=300` percent) and caption box background
    /// opacity (`0.0..=1.0`), immediately repainting paused frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the active `libmpv` session rejects the style update.
    pub fn set_caption_style(
        &self,
        font_scale_pct: u16,
        bg_opacity: f32,
    ) -> Result<(), PlayerError> {
        let clamped_scale = font_scale_pct.clamp(50, 300);
        let clamped_alpha = clamp_finite(bg_opacity, 0.0, 1.0, 0.75);
        let mut guard = self.lock_inner()?;
        guard.caption_font_scale_pct = clamped_scale;
        guard.subtitle_style.background_opacity = (clamped_alpha * 100.0).round() as u8;
        if let Some(sess) = guard.session.as_ref() {
            let _ = sess.set_property_f64("sub-scale", f64::from(clamped_scale) / 100.0);
            let _ = sess
                .set_property_string("sub-back-color", &format!("0.0/0.0/0.0/{clamped_alpha:.3}"));
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Updates full Subtitle Studio styling (`sub-font`, `sub-color`, `sub-border-size`,
    /// `sub-pos`, `sub-scale`, and `sub-back-color`), immediately repainting paused frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the engine state lock is poisoned.
    pub fn set_caption_style_full(
        &self,
        font_family: Option<&str>,
        color_hex: &str,
        border_size: f32,
        pos_percent: u8,
        scale_percent: u16,
        background_opacity: u8,
    ) -> Result<(), PlayerError> {
        let norm_font = font_family
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(ToOwned::to_owned);
        let norm_color = normalize_mpv_hex_color(color_hex, "#FFFFFF");
        let clamped_border = clamp_finite(border_size, 0.0, 6.0, 2.5);
        let clamped_pos = pos_percent.min(100);
        let clamped_scale = scale_percent.clamp(50, 300);
        let clamped_bg_pct = background_opacity.min(100);
        let clamped_alpha = f32::from(clamped_bg_pct) / 100.0;

        let mut guard = self.lock_inner()?;
        guard.subtitle_style.font_family = norm_font.clone();
        guard.subtitle_style.text_color_hex = norm_color.clone();
        guard.subtitle_style.border_size = clamped_border;
        guard.subtitle_style.vertical_pos_percent = clamped_pos;
        guard.subtitle_style.background_opacity = clamped_bg_pct;
        guard.caption_font_scale_pct = clamped_scale;

        if let Some(sess) = guard.session.as_ref() {
            let font_val = norm_font.as_deref().unwrap_or("sans-serif");
            let _ = sess.set_property_string("sub-font", font_val);
            let _ = sess.set_property_string("sub-color", &norm_color);
            let _ = sess.set_property_f64("sub-border-size", f64::from(clamped_border));
            let _ = sess.set_property_i64("sub-pos", i64::from(clamped_pos));
            let _ = sess.set_property_f64("sub-scale", f64::from(clamped_scale) / 100.0);
            let _ = sess
                .set_property_string("sub-back-color", &format!("0.0/0.0/0.0/{clamped_alpha:.3}"));
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Persists and applies the complete [`SubtitleStyleSettings`] Subtitle Studio configuration
    /// plus `scale_percent` (`50..=300`) live to `libmpv` best-effort, immediately repainting
    /// paused frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the engine state lock is poisoned.
    pub fn set_subtitle_style(
        &self,
        style: &SubtitleStyleSettings,
        scale_percent: u16,
    ) -> Result<(), PlayerError> {
        let clamped_scale = scale_percent.clamp(50, 300);
        let mut guard = self.lock_inner()?;
        let needs_track_refresh = guard.subtitle_style.font_family != style.font_family
            || guard.subtitle_style.bold != style.bold
            || guard.subtitle_style.italic != style.italic
            || guard.subtitle_style.border_style != style.border_style
            || guard.subtitle_style.ass_override != style.ass_override
            || (guard.subtitle_style.background_opacity == 0) != (style.background_opacity == 0);
        guard.subtitle_style = style.clone();
        guard.caption_font_scale_pct = clamped_scale;
        if let Some(sess) = guard.session.as_ref() {
            apply_subtitle_style(sess, style, clamped_scale);
            if needs_track_refresh {
                refresh_active_sub_tracks(sess);
            }
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Sets live subtitle timing synchronization offset in milliseconds (`-10000..=10000` ms) via
    /// `sub-delay`, immediately repainting paused frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the active `libmpv` session rejects the property update.
    pub fn set_subtitle_delay_ms(&self, delay_ms: i32) -> Result<(), PlayerError> {
        let clamped = delay_ms.clamp(-10_000, 10_000);
        let mut guard = self.lock_inner()?;
        guard.subtitle_delay_ms = clamped;
        if let Some(sess) = guard.session.as_ref() {
            sess.set_property_f64("sub-delay", f64::from(clamped) / 1000.0)?;
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Enables or disables HDR-to-SDR BT.2390 tone-mapping (`tone-mapping` / `target-trc`) for
    /// SDR displays, immediately repainting paused frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the state lock is poisoned.
    pub fn set_hdr_to_sdr(&self, enabled: bool) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        guard.hdr_to_sdr = enabled;
        let shader_tm = guard.video_shaders.hdr_tone_mapping;
        if let Some(sess) = guard.session.as_ref() {
            let tm_val = if enabled && shader_tm == HdrToneMappingMode::Auto {
                "bt.2390"
            } else {
                shader_tm.mpv_value()
            };
            let _ = sess.set_property_string("tone-mapping", tm_val);
            let _ = sess.set_property_string("target-trc", if enabled { "srgb" } else { "auto" });
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Lists available audio output device identifiers reported by `libmpv` (always starting with
    /// `"auto"`).
    #[must_use]
    pub fn list_audio_devices(&self) -> Vec<String> {
        self.list_audio_device_entries()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }

    /// Lists available `(device_id, human_description)` audio output device entries from `libmpv`
    /// (always starting with `("auto", "System Default (Auto)")`).
    #[must_use]
    pub fn list_audio_device_entries(&self) -> Vec<(String, String)> {
        let mut out = vec![("auto".to_owned(), "System Default (Auto)".to_owned())];
        let raw_json = self.inner.lock().ok().and_then(|g| {
            g.session
                .as_ref()
                .and_then(|s| s.get_property_string("audio-device-list"))
        });
        let Some(json) = raw_json else {
            return out;
        };
        if let Ok(parsed) = serde_json::from_str::<Vec<MpvAudioDeviceEntry>>(&json) {
            for dev in parsed {
                let id = dev.name.trim();
                if id.is_empty() || id.eq_ignore_ascii_case("auto") {
                    continue;
                }
                let desc = dev.description.trim();
                let label = if desc.is_empty() {
                    id.to_owned()
                } else {
                    desc.to_owned()
                };
                if !out.iter().any(|(existing, _)| existing == id) {
                    out.push((id.to_owned(), label));
                }
            }
        }
        out
    }

    /// Selects the active `libmpv` audio output device (`None` or `"auto"` selects the OS default).
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the active `libmpv` session rejects the device identifier.
    pub fn set_audio_device(&self, device: Option<&str>) -> Result<(), PlayerError> {
        let normalized = device
            .map(str::trim)
            .filter(|d| !d.is_empty() && !d.eq_ignore_ascii_case("auto"))
            .map(ToOwned::to_owned);
        let mut guard = self.lock_inner()?;
        guard.audio_device = normalized.clone();
        if let Some(sess) = guard.session.as_ref() {
            sess.set_property_string("audio-device", normalized.as_deref().unwrap_or("auto"))?;
        }
        Ok(())
    }

    /// Sets audio mute state.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn set_muted(&self, muted: bool) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_flag("mute", muted)?;
        guard.telemetry.muted = muted;
        Ok(())
    }

    /// Toggles audio-only mode (`vid=no` / `vid=auto`) without reloading the stream.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn set_audio_only(&self, audio_only: bool) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_string("vid", if audio_only { "no" } else { "auto" })?;
        guard.telemetry.audio_only = audio_only;
        self.signal.audio_only.store(audio_only, Ordering::Release);
        drop(guard);
        if audio_only && let Ok(mut slot) = self.front.lock() {
            slot.has_frame = false;
        }
        self.signal.wake_ui_surfaces();
        if !audio_only {
            self.signal.signal_force_rerender();
        }
        Ok(())
    }

    /// Enables or disables whole-video looping (`loop-file=inf` / `no`).
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn set_loop_video(&self, enabled: bool) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_string("loop-file", if enabled { "inf" } else { "no" })?;
        guard.telemetry.looping = enabled;
        Ok(())
    }

    /// Configures or clears an inclusive A-B loop with optional finite repeat count (`None` = infinite).
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if `end <= start` or [`PlayerError`] on engine error.
    pub fn set_ab_loop(
        &self,
        range: Option<AbLoopRange>,
        repeats: Option<u32>,
    ) -> Result<(), PlayerError> {
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        match range {
            Some(ab) => {
                if ab.end <= ab.start {
                    return Err(PlayerError::InvalidParameter(
                        "A-B loop end must be strictly greater than start".to_owned(),
                    ));
                }
                sess.set_property_f64("ab-loop-a", ab.start.as_secs_f64())?;
                sess.set_property_f64("ab-loop-b", ab.end.as_secs_f64())?;
                let count_str = match repeats {
                    Some(n) if n > 0 => n.to_string(),
                    _ => "inf".to_owned(),
                };
                sess.set_property_string("ab-loop-count", &count_str)
            }
            None => {
                sess.set_property_string("ab-loop-a", "no")?;
                sess.set_property_string("ab-loop-b", "no")?;
                sess.set_property_string("ab-loop-count", "inf")
            }
        }
    }

    /// Applies real-time color and tone filters to the running `libmpv` pipeline, preserving
    /// active transforms and video quality shaders and immediately refreshing paused frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the filter update.
    pub fn set_filters(&self, filters: &VideoFilterSettings) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let transform = guard.video_transform;
        let shaders = guard.video_shaders.clone();
        let sess = require_session(&guard)?;
        apply_filters_transform_and_shaders(sess, filters, &transform, &shaders)?;
        guard.video_filters = filters.clone();
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Applies horizontal flip (`vf=hflip`) and 90-degree clockwise rotation (`video-rotate`),
    /// preserving active color filters and video quality shaders and immediately refreshing paused
    /// frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the transform update.
    pub fn set_transform(&self, transform: &VideoTransformSettings) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        let filters = guard.video_filters.clone();
        let shaders = guard.video_shaders.clone();
        let sess = require_session(&guard)?;
        apply_filters_transform_and_shaders(sess, &filters, transform, &shaders)?;
        guard.video_transform = *transform;
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Applies HDR tone-mapping, debanding, ICC auto-profile, optional GLSL shaders, and
    /// upscaling/sharpening filters without clobbering existing color filters or transforms.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if the active `libmpv` session rejects the combined `vf` filter
    /// chain.
    pub fn set_video_quality_shaders(
        &self,
        shaders: &VideoQualityShaderSettings,
    ) -> Result<(), PlayerError> {
        let mut guard = self.lock_inner()?;
        guard.video_shaders = shaders.clone();
        let filters = guard.video_filters.clone();
        let transform = guard.video_transform;
        if let Some(sess) = guard.session.as_ref() {
            apply_video_shader_props_exact(sess, shaders);
            let vf = build_mpv_video_filter_chain_with_shaders(&filters, transform, shaders);
            sess.set_property_string("vf", &vf)?;
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Shows or hides rendered subtitles (`sub-visibility`), immediately repainting paused frames.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn set_captions_visible(&self, visible: bool) -> Result<(), PlayerError> {
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        let res = sess.set_property_flag("sub-visibility", visible);
        if visible {
            let has_sid = sess.get_property_i64("sid").is_some_and(|id| id > 0);
            if !has_sid {
                let _ = sess.set_property_string("sid", "auto");
            }
            apply_subtitle_style(sess, &guard.subtitle_style, guard.caption_font_scale_pct);
        }
        drop(guard);
        self.signal.signal_force_rerender();
        res
    }

    /// Selects a loaded subtitle track by BCP-47 language code (`None` disables captions),
    /// attaching the normalized WebVTT URL on demand if not yet present in `track-list`.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn select_caption(&self, language_code: Option<&str>) -> Result<(), PlayerError> {
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        let result = match language_code.map(str::trim).filter(|c| !c.is_empty()) {
            None => {
                let _ = sess.set_property_flag("sub-visibility", false);
                sess.set_property_string("sid", "no")
            }
            Some(code) => {
                let _ = sess.set_property_flag("sub-visibility", true);
                let tracks = sess.query_tracks();
                let res = if let Some(sid) =
                    find_matching_sub_track_id(&tracks, &guard.current_captions, code)
                {
                    sess.set_property_string("sid", &sid)
                } else if let Some(cap) = guard
                    .current_captions
                    .iter()
                    .find(|c| c.language_code.eq_ignore_ascii_case(code))
                {
                    let norm_url = normalize_mpv_subtitle_url(&cap.url);
                    if cap.language_code.trim().is_empty() {
                        sess.run_command(&["sub-add", &norm_url, "select", &cap.label])
                    } else {
                        sess.run_command(&[
                            "sub-add",
                            &norm_url,
                            "select",
                            &cap.label,
                            &cap.language_code,
                        ])
                    }
                } else {
                    let _ = sess.set_property_string("slang", code);
                    sess.set_property_string("sid", "auto")
                };
                apply_subtitle_style(sess, &guard.subtitle_style, guard.caption_font_scale_pct);
                refresh_active_sub_tracks(sess);
                res
            }
        };
        drop(guard);
        self.signal.signal_force_rerender();
        result
    }

    /// Selects or disables the simultaneous secondary subtitle track (`secondary-sid`) by BCP-47
    /// language code (`None` or empty clears `secondary-sid`).
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the property update.
    pub fn select_secondary_caption(&self, language_code: Option<&str>) -> Result<(), PlayerError> {
        let normalized = language_code
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(ToOwned::to_owned);
        let mut guard = self.lock_inner()?;
        guard.secondary_caption_language = normalized.clone();
        let captions = guard.current_captions.clone();
        let sess = require_session(&guard)?;

        let result = match normalized.as_deref() {
            None => {
                let _ = sess.set_property_flag("secondary-sub-visibility", false);
                sess.set_property_string("secondary-sid", "no")
            }
            Some(code) => {
                let _ = sess.set_property_flag("secondary-sub-visibility", true);
                let tracks = sess.query_tracks();
                if let Some(sid) = find_matching_sub_track_id(&tracks, &captions, code) {
                    sess.set_property_string("secondary-sid", &sid)
                } else {
                    sess.set_property_string("secondary-sid", "auto")
                }
            }
        };
        drop(guard);
        self.signal.signal_force_rerender();
        result
    }

    /// Loads and selects an external subtitle URL or filesystem path.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects `sub-add`.
    pub fn load_subtitle_url(&self, url: &str, title: Option<&str>) -> Result<(), PlayerError> {
        let norm_url = normalize_mpv_subtitle_url(url);
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        let _ = sess.set_property_flag("sub-visibility", true);
        let res = match title.map(str::trim).filter(|t| !t.is_empty()) {
            Some(label) => sess.run_command(&["sub-add", &norm_url, "select", label]),
            None => sess.run_command(&["sub-add", &norm_url, "select"]),
        };
        apply_subtitle_style(sess, &guard.subtitle_style, guard.caption_font_scale_pct);
        refresh_active_sub_tracks(sess);
        drop(guard);
        self.signal.signal_force_rerender();
        res
    }

    /// Loads a subtitle URL via `sub-add <url> auto <title>` and selects the newly added track as
    /// `secondary-sid`, enabling `secondary-sub-visibility=yes`.
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if `url` is empty, or [`PlayerError`] if `libmpv`
    /// is unavailable or rejects the command.
    pub fn load_secondary_subtitle_url(
        &self,
        url: &str,
        title: Option<&str>,
    ) -> Result<(), PlayerError> {
        let trimmed_url = normalize_mpv_subtitle_url(url);
        if trimmed_url.is_empty() {
            return Err(PlayerError::InvalidParameter(
                "secondary subtitle URL must not be empty".to_owned(),
            ));
        }
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        let before_ids: Vec<i64> = sess
            .query_tracks()
            .into_iter()
            .filter(|t| t.track_type == "sub")
            .map(|t| t.id)
            .collect();
        match title.map(str::trim).filter(|t| !t.is_empty()) {
            Some(label) => sess.run_command(&["sub-add", &trimmed_url, "auto", label])?,
            None => sess.run_command(&["sub-add", &trimmed_url, "auto"])?,
        }
        let after_tracks = sess.query_tracks();
        let _ = sess.set_property_flag("secondary-sub-visibility", true);
        let result = if let Some(new_id) =
            find_newly_added_sub_track_id(&before_ids, &after_tracks, &trimmed_url)
        {
            sess.set_property_string("secondary-sid", &new_id.to_string())
        } else {
            sess.set_property_string("secondary-sid", "auto")
        };
        apply_subtitle_style(sess, &guard.subtitle_style, guard.caption_font_scale_pct);
        drop(guard);
        self.signal.signal_force_rerender();
        result
    }

    /// Validates and loads a local subtitle file on disk as either the primary (`sid`) or
    /// secondary (`secondary-sid`) subtitle track.
    ///
    /// # Errors
    /// Returns [`PlayerError::InvalidParameter`] if `path` is missing, unsupported, or non-UTF-8,
    /// or [`PlayerError`] if `libmpv` is unavailable or rejects the command.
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

        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        let result = if !as_secondary {
            let _ = sess.set_property_flag("sub-visibility", true);
            sess.run_command(&["sub-add", path_str, "select"])
        } else {
            let before_ids: Vec<i64> = sess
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
                Some(label) => sess.run_command(&["sub-add", path_str, "auto", label])?,
                None => sess.run_command(&["sub-add", path_str, "auto"])?,
            }
            let after_tracks = sess.query_tracks();
            let _ = sess.set_property_flag("secondary-sub-visibility", true);
            if let Some(new_id) =
                find_newly_added_sub_track_id(&before_ids, &after_tracks, path_str)
            {
                sess.set_property_string("secondary-sid", &new_id.to_string())
            } else {
                sess.set_property_string("secondary-sid", "auto")
            }
        };
        drop(guard);
        self.signal.signal_force_rerender();
        result
    }

    /// Advances playback forward by exactly one decoded video frame (`frame-step`) and wakes the
    /// render worker to present the stepped frame immediately.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the command.
    pub fn frame_step(&self) -> Result<(), PlayerError> {
        self.signal.clear_pending_seek();
        let mut guard = self.lock_inner()?;
        let pos = {
            let sess = require_session(&guard)?;
            sess.run_command(&["frame-step"])?;
            sess.get_property_f64("time-pos")
        };
        guard.telemetry.state = PlaybackState::Paused;
        if let Some(pos) = pos
            && pos.is_finite()
            && pos >= 0.0
        {
            guard.telemetry.position_secs = pos;
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Steps playback backward by exactly one decoded video frame (`frame-back-step`) and wakes
    /// the render worker to present the stepped frame immediately.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the command.
    pub fn frame_back_step(&self) -> Result<(), PlayerError> {
        self.signal.clear_pending_seek();
        let mut guard = self.lock_inner()?;
        let pos = {
            let sess = require_session(&guard)?;
            sess.run_command(&["frame-back-step"])?;
            sess.get_property_f64("time-pos")
        };
        guard.telemetry.state = PlaybackState::Paused;
        if let Some(pos) = pos
            && pos.is_finite()
            && pos >= 0.0
        {
            guard.telemetry.position_secs = pos;
        }
        drop(guard);
        self.signal.signal_force_rerender();
        Ok(())
    }

    /// Selects an audio track identifier (`"auto"`, `"no"`, or numeric track id).
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the update.
    pub fn select_audio_track(&self, track_id: &str) -> Result<(), PlayerError> {
        let guard = self.lock_inner()?;
        let sess = require_session(&guard)?;
        sess.set_property_string("aid", track_id)
    }

    /// Non-blockingly drains pending `libmpv` lifecycle events and queries a fresh
    /// [`NativePlaybackTelemetry`] snapshot (zero background spin thread required).
    #[must_use]
    pub fn snapshot(&self) -> NativePlaybackTelemetry {
        let Ok(mut guard) = self.inner.lock() else {
            return NativePlaybackTelemetry::default();
        };

        let MpvEngineInner {
            session,
            telemetry,
            current_captions,
            pending_captions_attach,
            secondary_caption_language,
            subtitle_style,
            caption_font_scale_pct,
            ..
        } = &mut *guard;

        let Some(sess) = session.as_ref() else {
            return telemetry.clone();
        };

        // Drain queued events non-blockingly (`timeout = 0.0`).
        for _ in 0..64 {
            // SAFETY: `sess.core.handle` is a live initialized `mpv_handle`.
            let ev_ptr = unsafe { (sess.core.lib.fns.wait_event)(sess.core.handle.as_ptr(), 0.0) };
            if ev_ptr.is_null() {
                break;
            }
            // SAFETY: Valid until next `mpv_wait_event` call.
            let (ev_id, ev_data) = unsafe { ((*ev_ptr).event_id, (*ev_ptr).data) };
            match ev_id {
                MPV_EVENT_NONE => break,
                MPV_EVENT_SHUTDOWN => {
                    telemetry.state = PlaybackState::Idle;
                    break;
                }
                MPV_EVENT_START_FILE => {
                    telemetry.state = PlaybackState::Buffering;
                    telemetry.error = None;
                }
                MPV_EVENT_FILE_LOADED => {
                    telemetry.error = None;
                    if *pending_captions_attach {
                        *pending_captions_attach = false;
                        for cap in current_captions.iter() {
                            let norm_url = normalize_mpv_subtitle_url(&cap.url);
                            if cap.language_code.trim().is_empty() {
                                let _ =
                                    sess.run_command(&["sub-add", &norm_url, "auto", &cap.label]);
                            } else {
                                let _ = sess.run_command(&[
                                    "sub-add",
                                    &norm_url,
                                    "auto",
                                    &cap.label,
                                    &cap.language_code,
                                ]);
                            }
                        }
                        if sess.get_property_flag("sub-visibility") == Some(true)
                            && !sess.get_property_i64("sid").is_some_and(|id| id > 0)
                        {
                            let _ = sess.set_property_string("sid", "auto");
                        }
                        apply_subtitle_style(sess, subtitle_style, *caption_font_scale_pct);
                        refresh_active_sub_tracks(sess);
                    }
                    if let Some(sec_lang) = secondary_caption_language.as_deref() {
                        let tracks = sess.query_tracks();
                        if let Some(sid) =
                            find_matching_sub_track_id(&tracks, current_captions, sec_lang)
                        {
                            let _ = sess.set_property_flag("secondary-sub-visibility", true);
                            let _ = sess.set_property_string("secondary-sid", &sid);
                        }
                    }
                }
                MPV_EVENT_PLAYBACK_RESTART => {
                    telemetry.error = None;
                }
                MPV_EVENT_END_FILE if !ev_data.is_null() => {
                    // SAFETY: `MPV_EVENT_END_FILE` delivers a `*const MpvEventEndFile` payload.
                    let end = unsafe { &*ev_data.cast::<MpvEventEndFile>() };
                    match end.reason {
                        MPV_END_FILE_REASON_EOF => telemetry.state = PlaybackState::Ended,
                        MPV_END_FILE_REASON_ERROR => {
                            telemetry.state = PlaybackState::Failed;
                            telemetry.error =
                                Some(format!("libmpv playback failed (code {})", end.error));
                        }
                        MPV_END_FILE_REASON_STOP => telemetry.state = PlaybackState::Idle,
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        if let Some(pos) = sess.get_property_f64("time-pos")
            && pos.is_finite()
            && pos >= 0.0
        {
            telemetry.position_secs = pos;
        }
        if let Some(dur) = sess.get_property_f64("duration")
            && dur.is_finite()
            && dur > 0.0
        {
            telemetry.duration_secs = Some(dur);
        }
        let cache = sess
            .get_property_f64("demuxer-cache-duration")
            .filter(|v| v.is_finite() && *v >= 0.0);
        telemetry.cache_duration_secs = cache;
        telemetry.buffered_secs = telemetry.position_secs + cache.unwrap_or(0.0);

        if let Some(muted) = sess.get_property_flag("mute") {
            telemetry.muted = muted;
        }
        if let Some(speed) = sess.get_property_f64("speed")
            && speed.is_finite()
            && speed > 0.0
        {
            telemetry.playback_rate = speed as f32;
        }

        let idle_active = sess.get_property_flag("idle-active").unwrap_or(false);
        let eof_reached = sess.get_property_flag("eof-reached").unwrap_or(false);
        let paused_for_cache = sess.get_property_flag("paused-for-cache").unwrap_or(false);
        let paused = sess.get_property_flag("pause");

        if !idle_active {
            if paused_for_cache {
                telemetry.state = PlaybackState::Buffering;
            } else if eof_reached {
                telemetry.state = PlaybackState::Ended;
            } else if let Some(is_paused) = paused {
                telemetry.state = if is_paused {
                    PlaybackState::Paused
                } else {
                    PlaybackState::Playing
                };
            }
        }

        telemetry.width = sess
            .get_property_i64("width")
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&w| w > 0);
        telemetry.height = sess
            .get_property_i64("height")
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&h| h > 0);
        telemetry.video_codec = sess.get_property_string("video-codec");
        telemetry.audio_codec = sess.get_property_string("audio-codec-name");
        telemetry.hwdec_active = sess.get_property_string("hwdec-current");
        telemetry.fps = sess
            .get_property_f64("estimated-vf-fps")
            .or_else(|| sess.get_property_f64("container-fps"))
            .filter(|v| v.is_finite() && *v > 0.0);
        telemetry.dropped_frames = sess
            .get_property_i64("frame-drop-count")
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(0);
        telemetry.active_sub_track_id = if sess.get_property_flag("sub-visibility") == Some(true) {
            sess.get_property_i64("sid").filter(|&id| id > 0)
        } else {
            None
        };

        telemetry.clone()
    }

    /// Cleanly tears down the async render worker, `libmpv` handle, and loopback [`StreamProxy`].
    /// Idempotent and automatically invoked on [`Drop`].
    pub fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        if let Ok(mut guard) = self.inner.lock() {
            guard.session = None;
            guard.telemetry.state = PlaybackState::Idle;
        }
        if let Ok(mut slot) = self.front.lock() {
            slot.bgra.clear();
            slot.bgra.shrink_to_fit();
            slot.has_frame = false;
        }
        if let Ok(mut proxy_guard) = self.proxy.lock()
            && let Some(proxy) = proxy_guard.take()
        {
            proxy.shutdown();
        }
    }

    fn ensure_proxy(&self, proxy_url: Option<&str>) -> Result<(), PlayerError> {
        let mut guard = self
            .proxy
            .lock()
            .map_err(|_| PlayerError::Internal("stream proxy lock poisoned".to_owned()))?;
        if guard.is_none() {
            let started = StreamProxy::start(proxy_url)
                .map_err(|err| PlayerError::Internal(err.to_string()))?;
            *guard = Some(started);
        }
        Ok(())
    }

    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, MpvEngineInner>, PlayerError> {
        self.inner
            .lock()
            .map_err(|_| PlayerError::Internal("mpv render engine lock poisoned".to_owned()))
    }
}

impl Drop for MpvRenderEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn require_session(guard: &MpvEngineInner) -> Result<&MpvRenderSession, PlayerError> {
    guard.session.as_ref().ok_or_else(|| {
        PlayerError::EngineUnavailable(
            guard
                .init_error
                .clone()
                .unwrap_or_else(|| "libmpv runtime is not loaded".to_owned()),
        )
    })
}

#[derive(Deserialize)]
struct MpvAudioDeviceEntry {
    name: String,
    #[serde(default)]
    description: String,
}

struct RuntimeAudioCaptionPrefs<'a> {
    audio_delay_ms: i32,
    subtitle_style: &'a SubtitleStyleSettings,
    caption_font_scale_pct: u16,
    subtitle_delay_ms: i32,
    hdr_to_sdr: bool,
    shaders: &'a VideoQualityShaderSettings,
    audio_device: Option<&'a str>,
}

fn refresh_active_sub_tracks(sess: &MpvRenderSession) {
    if let Some(sid) = sess.get_property_i64("sid").filter(|&id| id > 0) {
        let sid_str = sid.to_string();
        let _ = sess.set_property_string("sid", "no");
        let _ = sess.set_property_string("sid", &sid_str);
    }
    if let Some(sec_sid) = sess.get_property_i64("secondary-sid").filter(|&id| id > 0) {
        let sec_str = sec_sid.to_string();
        let _ = sess.set_property_string("secondary-sid", "no");
        let _ = sess.set_property_string("secondary-sid", &sec_str);
    }
}

fn apply_subtitle_style(
    sess: &MpvRenderSession,
    style: &SubtitleStyleSettings,
    scale_percent: u16,
) {
    let font = style
        .font_family
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .unwrap_or_else(default_mpv_subtitle_font);
    let font_size = style.font_size.clamp(16, 96);
    let scale = scale_percent.clamp(50, 300);
    let text_color = format_mpv_argb_hex(&style.text_color_hex, style.text_opacity);
    let border_size = clamp_finite(style.border_size, 0.0, 8.0, 2.4);
    let border_color = format_mpv_argb_hex(&style.border_color_hex, style.border_opacity);
    let shadow_offset = clamp_finite(style.shadow_offset, 0.0, 8.0, 1.8);
    let shadow_color = format_mpv_argb_hex(&style.shadow_color_hex, style.shadow_opacity);
    let blur = clamp_finite(style.blur, 0.0, 10.0, 0.3);
    let back_color = format_mpv_argb_hex(&style.background_color_hex, style.background_opacity);
    let spacing = clamp_finite(style.letter_spacing, -2.0, 10.0, 0.0);
    let pos = style.vertical_pos_percent.min(100);
    let sec_pos = style.secondary_pos_percent.min(100);
    let sec_delay = style.secondary_delay_ms.clamp(-10_000, 10_000);
    let margin_x = style.margin_x.min(150);
    let margin_y = style.margin_y.min(150);

    let _ = sess.set_property_string("sub-font", font);
    let _ = sess.set_property_i64("sub-font-size", i64::from(font_size));
    let _ = sess.set_property_f64("sub-scale", f64::from(scale) / 100.0);
    let _ = sess.set_property_flag("sub-bold", style.bold);
    let _ = sess.set_property_flag("sub-italic", style.italic);
    let _ = sess.set_property_string("sub-color", &text_color);
    let _ = sess.set_property_f64("sub-blur", f64::from(blur));
    let _ = sess.set_property_f64("sub-spacing", f64::from(spacing));
    let _ = sess.set_property_string("sub-align-x", style.align_x.mpv_value());
    let _ = sess.set_property_string("sub-align-y", style.align_y.mpv_value());
    let _ = sess.set_property_i64("sub-pos", i64::from(pos));
    let _ = sess.set_property_i64("secondary-sub-pos", i64::from(sec_pos));
    let _ = sess.set_property_f64("secondary-sub-delay", f64::from(sec_delay) / 1000.0);
    let _ = sess.set_property_i64("sub-margin-x", i64::from(margin_x));
    let _ = sess.set_property_i64("sub-margin-y", i64::from(margin_y));
    let _ = sess.set_property_flag("sub-use-margins", style.use_margins);
    let _ = sess.set_property_string("sub-ass-override", style.ass_override.mpv_value());
    let _ = sess.set_property_flag("sub-fix-timing", style.fix_timing);

    // `sub-shadow-color` and `sub-back-color` alias the same underlying `libmpv` field, and
    // `sub-border-style` changes which property colors the outline vs. box fill. Configure them
    // strictly by active border mode so drop shadows are never wiped out by a 0% box alpha.
    match style.border_style {
        SubtitleBorderStyle::OutlineAndShadow if style.background_opacity == 0 => {
            let _ = sess.set_property_string("sub-border-style", "outline-and-shadow");
            let _ = sess.set_property_f64("sub-border-size", f64::from(border_size));
            let _ = sess.set_property_f64("sub-outline-size", f64::from(border_size));
            let _ = sess.set_property_string("sub-border-color", &border_color);
            let _ = sess.set_property_string("sub-outline-color", &border_color);
            let _ = sess.set_property_f64("sub-shadow-offset", f64::from(shadow_offset));
            let _ = sess.set_property_string("sub-shadow-color", &shadow_color);
        }
        SubtitleBorderStyle::OpaqueBox => {
            let pad = border_size.max(3.0);
            let _ = sess.set_property_string("sub-border-style", "opaque-box");
            let _ = sess.set_property_f64("sub-border-size", f64::from(pad));
            let _ = sess.set_property_f64("sub-outline-size", f64::from(pad));
            let _ = sess.set_property_string("sub-border-color", &back_color);
            let _ = sess.set_property_string("sub-outline-color", &back_color);
            let _ = sess.set_property_f64("sub-shadow-offset", f64::from(shadow_offset));
            let box_shadow = if shadow_offset > 0.05 && style.shadow_opacity > 0 {
                shadow_color.as_str()
            } else {
                "#00000000"
            };
            let _ = sess.set_property_string("sub-back-color", box_shadow);
        }
        SubtitleBorderStyle::BackgroundBox | SubtitleBorderStyle::OutlineAndShadow => {
            if sess
                .set_property_string("sub-border-style", "background-box")
                .is_ok()
            {
                let _ = sess.set_property_f64("sub-border-size", f64::from(border_size));
                let _ = sess.set_property_f64("sub-outline-size", f64::from(border_size));
                let _ = sess.set_property_string("sub-border-color", &border_color);
                let _ = sess.set_property_string("sub-outline-color", &border_color);
                let _ =
                    sess.set_property_f64("sub-shadow-offset", f64::from(shadow_offset.max(3.0)));
                let _ = sess.set_property_string("sub-back-color", &back_color);
            } else {
                let pad = border_size.max(3.0);
                let _ = sess.set_property_string("sub-border-style", "opaque-box");
                let _ = sess.set_property_f64("sub-border-size", f64::from(pad));
                let _ = sess.set_property_f64("sub-outline-size", f64::from(pad));
                let _ = sess.set_property_string("sub-border-color", &back_color);
                let _ = sess.set_property_string("sub-outline-color", &back_color);
                let _ = sess.set_property_f64("sub-shadow-offset", 0.0);
            }
        }
    }
}

fn apply_persisted_prefs_to_session(sess: &MpvRenderSession, inner: &MpvEngineInner) {
    let af = build_mpv_audio_filter_chain_with_eq(
        inner.audio_enhancement,
        &inner.equalizer,
        inner.loudness_norm,
        inner.skip_silence,
    );
    let _ = sess.set_property_string("af", &af);
    let _ = apply_filters_transform_and_shaders(
        sess,
        &inner.video_filters,
        &inner.video_transform,
        &inner.video_shaders,
    );
    apply_audio_and_caption_prefs(
        sess,
        &RuntimeAudioCaptionPrefs {
            audio_delay_ms: inner.audio_delay_ms,
            subtitle_style: &inner.subtitle_style,
            caption_font_scale_pct: inner.caption_font_scale_pct,
            subtitle_delay_ms: inner.subtitle_delay_ms,
            hdr_to_sdr: inner.hdr_to_sdr,
            shaders: &inner.video_shaders,
            audio_device: inner.audio_device.as_deref(),
        },
    );
}

fn apply_video_shader_props_exact(sess: &MpvRenderSession, shaders: &VideoQualityShaderSettings) {
    let _ = sess.set_property_string("tone-mapping", shaders.hdr_tone_mapping.mpv_value());
    let _ = sess.set_property_string("deband", if shaders.deband_enabled { "yes" } else { "no" });
    let _ = sess.set_property_string(
        "icc-profile-auto",
        if shaders.icc_profile_auto {
            "yes"
        } else {
            "no"
        },
    );
    let glsl = format_glsl_shaders_list(&shaders.custom_glsl_shaders);
    let _ = sess.set_property_string("glsl-shaders", &glsl);
}

fn apply_audio_and_caption_prefs(sess: &MpvRenderSession, prefs: &RuntimeAudioCaptionPrefs<'_>) {
    let _ = sess.set_property_f64("audio-delay", f64::from(prefs.audio_delay_ms) / 1000.0);
    apply_subtitle_style(sess, prefs.subtitle_style, prefs.caption_font_scale_pct);
    let _ = sess.set_property_f64("sub-delay", f64::from(prefs.subtitle_delay_ms) / 1000.0);

    let effective_tm =
        if prefs.hdr_to_sdr && prefs.shaders.hdr_tone_mapping == HdrToneMappingMode::Auto {
            "bt.2390"
        } else {
            prefs.shaders.hdr_tone_mapping.mpv_value()
        };
    let _ = sess.set_property_string("tone-mapping", effective_tm);
    let _ = sess.set_property_string("target-trc", if prefs.hdr_to_sdr { "srgb" } else { "auto" });
    let _ = sess.set_property_string(
        "deband",
        if prefs.shaders.deband_enabled {
            "yes"
        } else {
            "no"
        },
    );
    let _ = sess.set_property_string(
        "icc-profile-auto",
        if prefs.shaders.icc_profile_auto {
            "yes"
        } else {
            "no"
        },
    );
    let glsl = format_glsl_shaders_list(&prefs.shaders.custom_glsl_shaders);
    let _ = sess.set_property_string("glsl-shaders", &glsl);

    if let Some(dev) = prefs.audio_device {
        let _ = sess.set_property_string("audio-device", dev);
    }
}

fn apply_filters_transform_and_shaders(
    sess: &MpvRenderSession,
    filters: &VideoFilterSettings,
    transform: &VideoTransformSettings,
    shaders: &VideoQualityShaderSettings,
) -> Result<(), PlayerError> {
    if filters.enabled {
        sess.set_property_i64(
            "brightness",
            map_filter_multiplier_to_mpv(filters.brightness),
        )?;
        sess.set_property_i64("contrast", map_filter_multiplier_to_mpv(filters.contrast))?;
        sess.set_property_i64(
            "saturation",
            map_filter_multiplier_to_mpv(filters.saturation),
        )?;
        sess.set_property_i64("hue", map_hue_deg_to_mpv(filters.hue_deg))?;
    } else {
        sess.set_property_i64("brightness", 0)?;
        sess.set_property_i64("contrast", 0)?;
        sess.set_property_i64("saturation", 0)?;
        sess.set_property_i64("hue", 0)?;
    }
    let deg_str = transform.rotation.degrees().to_string();
    sess.set_property_string("video-rotate", &deg_str)?;
    let vf = build_mpv_video_filter_chain_with_shaders(filters, *transform, shaders);
    sess.set_property_string("vf", &vf)
}

fn clamp_finite(val: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if val.is_finite() {
        val.clamp(min, max)
    } else {
        fallback
    }
}

fn is_http_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sw_render_dimensions_cap_at_1080p_and_preserve_even_alignment() {
        assert_eq!(compute_sw_render_dimensions(1280, 720), (1280, 720));
        assert_eq!(compute_sw_render_dimensions(3840, 2160), (1920, 1080));
        assert_eq!(compute_sw_render_dimensions(873, 441), (872, 440));
        assert_eq!(compute_sw_render_dimensions(0, 0), (1, 1));
    }

    #[test]
    fn encodes_bgra_frame_to_valid_png_with_swizzled_rgba() {
        // 2x1 BGRA: pixel 0 = pure blue (B=255,G=0,R=0,A=0), pixel 1 = pure red (B=0,G=0,R=255,A=0).
        let bgra = [255u8, 0, 0, 0, 0, 0, 255, 0];
        let png_bytes = encode_bgra_to_png(2, 1, &bgra).expect("encode png");
        assert!(png_bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().expect("read png header");
        let mut decoded = vec![0u8; reader.output_buffer_size().expect("buf size")];
        let info = reader.next_frame(&mut decoded).expect("decode png frame");
        assert_eq!(info.width, 2);
        assert_eq!(info.height, 1);
        assert_eq!(&decoded[..8], &[0, 0, 255, 255, 255, 0, 0, 255]);

        // JPEG encoding produces valid SOI header (`FF D8 FF`).
        let jpeg_bytes =
            encode_bgra_frame(2, 1, &bgra, ScreenshotFormat::Jpeg, 85).expect("encode jpeg");
        assert!(jpeg_bytes.starts_with(&[0xFF, 0xD8, 0xFF]));

        // WebP encoding produces valid `RIFF....WEBP` container header.
        let webp_bytes =
            encode_bgra_frame(2, 1, &bgra, ScreenshotFormat::Webp, 90).expect("encode webp");
        assert!(webp_bytes.len() > 12);
        assert_eq!(&webp_bytes[0..4], b"RIFF");
        assert_eq!(&webp_bytes[8..12], b"WEBP");
    }

    #[test]
    fn engine_handles_missing_explicit_library_cleanly_without_panicking() {
        let missing = PathBuf::from("nonexistent-ecclesia-libmpv-9999.dll");
        let engine = MpvRenderEngine::new_shared(
            Some(PathBuf::from("nonexistent-packs-dir")),
            Some(missing),
            None,
        );
        let waker_id = engine.register_frame_waker(Arc::new(|| {}));
        engine.unregister_frame_waker(waker_id);
        let _snap = engine.snapshot();
        engine.shutdown();
    }

    #[test]
    fn multi_surface_arbitration_uses_largest_surface_without_ping_pong() {
        let signal = RenderSignalState::new();
        let watch_id = signal.next_waker_id.fetch_add(1, Ordering::Relaxed);
        let pip_id = signal.next_waker_id.fetch_add(1, Ordering::Relaxed);
        signal
            .wakers
            .lock()
            .expect("wakers")
            .push(SurfaceRegistration {
                id: watch_id,
                waker: Arc::new(|| {}),
                size: None,
            });
        signal
            .wakers
            .lock()
            .expect("wakers")
            .push(SurfaceRegistration {
                id: pip_id,
                waker: Arc::new(|| {}),
                size: None,
            });

        // Main Watch at 1280x720 + smaller PiP at 480x270 stays pinned to 1280x720.
        signal.update_surface_size(watch_id, 1280, 720);
        signal.update_surface_size(pip_id, 480, 270);
        assert_eq!(signal.target_width.load(Ordering::Acquire), 1280);
        assert_eq!(signal.target_height.load(Ordering::Acquire), 720);

        // Resizing PiP larger than Watch upgrades target resolution cleanly.
        signal.update_surface_size(pip_id, 1600, 900);
        assert_eq!(signal.target_width.load(Ordering::Acquire), 1600);
        assert_eq!(signal.target_height.load(Ordering::Acquire), 900);

        // Shrinking PiP back to 720x405 falls back to Watch's 1280x720.
        signal.update_surface_size(pip_id, 720, 405);
        assert_eq!(signal.target_width.load(Ordering::Acquire), 1280);
        assert_eq!(signal.target_height.load(Ordering::Acquire), 720);

        // Unmounting Watch promotes PiP's 720x405 as the active target size.
        signal.remove_surface(watch_id);
        assert_eq!(signal.target_width.load(Ordering::Acquire), 720);
        assert_eq!(signal.target_height.load(Ordering::Acquire), 405);
    }

    #[test]
    fn seek_queue_coalesces_rapid_targets_and_clears_on_video_switch() {
        let signal = RenderSignalState::new();
        {
            let mut state = signal.seek_lock.lock().expect("seek lock");
            state.last_dispatch = Some(Instant::now());
            state.pending = Some((120.0, false));
            state.pending = Some((480.5, false));
            assert_eq!(state.pending, Some((480.5, false)));
        }
        signal.clear_pending_seek();
        let state = signal.seek_lock.lock().expect("seek lock");
        assert!(state.pending.is_none());
        assert!(state.last_dispatch.is_none());
    }

    #[test]
    fn engine_persists_eq_shaders_and_subtitle_studio_state_without_runtime() {
        let missing = PathBuf::from("nonexistent-ecclesia-libmpv-9999.dll");
        let engine = MpvRenderEngine::new_shared(
            Some(PathBuf::from("nonexistent-packs-dir")),
            Some(missing),
            None,
        );

        let eq = AudioEqualizerSettings {
            enabled: true,
            mono_downmix: true,
            ..AudioEqualizerSettings::default()
        };
        engine.set_audio_equalizer(&eq).expect("persist eq");

        let shaders = VideoQualityShaderSettings {
            hdr_tone_mapping: HdrToneMappingMode::Spline,
            deband_enabled: true,
            icc_profile_auto: true,
            ..VideoQualityShaderSettings::default()
        };
        engine
            .set_video_quality_shaders(&shaders)
            .expect("persist shaders");

        engine
            .set_subtitle_delay_ms(25_000)
            .expect("persist clamped subtitle delay");
        engine
            .set_caption_style_full(Some("Segoe UI"), "#ffdd00", 3.5, 90, 125, 60)
            .expect("persist full subtitle studio style");

        // Reject missing external subtitle files before requiring a runtime session.
        let missing_sub = Path::new("definitely-missing-captions-9999.vtt");
        assert!(matches!(
            engine.add_external_subtitle_file(missing_sub, false),
            Err(PlayerError::InvalidParameter(_))
        ));
        assert!(matches!(
            engine.load_secondary_subtitle_url("   ", None),
            Err(PlayerError::InvalidParameter(_))
        ));

        {
            let guard = engine.inner.lock().expect("inner lock");
            assert_eq!(guard.equalizer, eq);
            assert_eq!(guard.video_shaders, shaders);
            assert_eq!(guard.subtitle_delay_ms, 10_000);
            assert_eq!(
                guard.subtitle_style.font_family.as_deref(),
                Some("Segoe UI")
            );
            assert_eq!(guard.subtitle_style.text_color_hex, "#FFDD00");
            assert!((guard.subtitle_style.border_size - 3.5).abs() < f32::EPSILON);
            assert_eq!(guard.subtitle_style.vertical_pos_percent, 90);
            assert_eq!(guard.caption_font_scale_pct, 125);
            assert_eq!(guard.subtitle_style.background_opacity, 60);
        }

        // Persist complete SubtitleStyleSettings preset and custom studio properties.
        let mut studio = ecclesia_tube_core::SubtitleStylePreset::StudyHighContrast.to_settings();
        studio.font_family = Some("Inter".to_owned());
        studio.align_x = ecclesia_tube_core::SubtitleAlignX::Left;
        studio.align_y = ecclesia_tube_core::SubtitleAlignY::Top;
        studio.ass_override = ecclesia_tube_core::SubtitleAssOverride::Force;
        studio.secondary_pos_percent = 12;
        studio.secondary_delay_ms = -350;
        studio.margin_x = 40;
        studio.margin_y = 28;
        studio.use_margins = false;
        studio.fix_timing = false;
        engine
            .set_subtitle_style(&studio, 420)
            .expect("persist full SubtitleStyleSettings");

        {
            let guard = engine.inner.lock().expect("inner lock");
            assert_eq!(guard.subtitle_style, studio);
            assert_eq!(guard.caption_font_scale_pct, 300);
        }

        engine.shutdown();
    }
}
