//! Pure-native playback engine coordinator: dynamic `libmpv` 0.42+ FFI backend, BGRA software
//! render engine (`MPV_RENDER_API_TYPE_SW`), in-process loopback range-chunking stream proxy,
//! integrated Player Enhancement Suite controls, 10 built-in external desktop media player
//! presets, telemetry, and engine router.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod external;
pub mod mpv;
pub mod native_engine;
pub mod router;
pub mod stream_proxy;
pub mod telemetry;

use std::path::PathBuf;

use thiserror::Error;

pub use external::{
    ALL_EXTERNAL_PRESETS, ExternalPlayerCommand, build_external_command, default_executable,
    discover_external_player, discover_installed_external_players, preset_display_name,
    spawn_external_player,
};
pub use mpv::{
    MAX_PLAYBACK_RATE, MAX_VOLUME_BOOST, MIN_PLAYBACK_RATE, MIN_VOLUME_BOOST, MPV_API_VERSION_MIN,
    MpvBackend, MpvConfig, MpvPlayerEvent, build_mpv_audio_filter_chain,
    build_mpv_audio_filter_chain_full, build_mpv_audio_filter_chain_with_eq,
    build_mpv_video_filter_chain, build_mpv_video_filter_chain_with_shaders,
    discover_libmpv_candidates, discover_libmpv_library, format_mpv_argb_hex, is_libmpv_available,
    map_filter_multiplier_to_mpv, map_hue_deg_to_mpv, probe_libmpv,
};
pub use native_engine::{
    CapturedFrame, MAX_SW_RENDER_HEIGHT, MAX_SW_RENDER_WIDTH, MPV_RENDER_API_TYPE_SW,
    MpvRenderEngine, NativePlaybackTelemetry, VideoFrameRef, compute_sw_render_dimensions,
    encode_bgra_frame, encode_bgra_to_png,
};
pub use router::{EngineStatusReport, PlayerRouter};
pub use stream_proxy::{
    DEFAULT_AUDIO_PROXY_CHUNK_BYTES, DEFAULT_PROXY_CHUNK_BYTES, INITIAL_BURST_CHUNK_BYTES,
    PINNED_HEADER_MAX_BYTES, SESSION_CACHE_MAX_BYTES, StreamProxy, extract_clen_query_param,
};
pub use telemetry::{
    PlayerTelemetry, SelectedMediaStreams, bcp47_language_match_rank, codec_matches_preference,
    select_audio_stream, select_best_video_stream, select_media_streams,
    select_media_streams_with_prefs, select_video_stream, target_max_height,
};

/// Error returned while probing, configuring, proxying, or launching playback backends.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PlayerCoordinatorError {
    /// Dynamic shared library (`libmpv`) could not be located or loaded.
    #[error("failed to load libmpv runtime from {path}: {detail}")]
    LibmpvLoad {
        /// Candidate library path that failed to load.
        path: PathBuf,
        /// OS dynamic loader error message.
        detail: String,
    },
    /// Local loopback range-chunking stream proxy could not start or bind.
    #[error("stream proxy error: {0}")]
    StreamProxy(String),
    /// Invalid external player URL or parameter.
    #[error("invalid media URL for external playback: {0}")]
    InvalidMediaUrl(String),
    /// External player process could not be spawned.
    #[error("failed to spawn external player {executable}: {detail}")]
    ExternalSpawn {
        /// Executable path or command name.
        executable: PathBuf,
        /// OS process spawn error message.
        detail: String,
    },
}
