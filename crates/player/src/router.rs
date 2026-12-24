//! Pure-native playback engine router coordinating `libmpv` and external player availability.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ecclesia_tube_core::{
    AbLoopRange, AudioEnhancementSettings, MediaQuality, MuteMode, PlaybackSnapshot, PlayerBackend,
    PlayerCapabilities, PlayerEngineKind, PlayerError, StreamManifest, VideoCodecPreference,
    VideoFilterSettings, VideoTransformSettings,
};
use serde::{Deserialize, Serialize};

use crate::external::discover_installed_external_players;
use crate::mpv::{MpvBackend, MpvConfig, discover_libmpv_library};
use crate::telemetry::PlayerTelemetry;

/// Diagnostic status snapshot describing available native playback engines and active selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineStatusReport {
    /// Engine preference requested by user settings.
    pub preferred: PlayerEngineKind,
    /// Concrete engine currently selected by the router.
    pub active: PlayerEngineKind,
    /// True when a compatible `libmpv` dynamic library was discovered on this system.
    pub libmpv_available: bool,
    /// Resolved `libmpv` library path if discovered.
    pub libmpv_path: Option<PathBuf>,
    /// Human-readable reason explaining why `libmpv` is inactive, if any.
    pub fallback_reason: Option<String>,
    /// Count of installed external desktop media players discovered on the system.
    pub external_players_found: usize,
}

#[derive(Debug)]
enum ActiveEngine {
    Libmpv(Box<MpvBackend>),
    Unavailable {
        reason: String,
        snapshot: PlaybackSnapshot,
    },
}

/// Pure-native [`PlayerBackend`] router managing `libmpv` playback with explicit diagnostics.
#[derive(Debug)]
pub struct PlayerRouter {
    preferred: PlayerEngineKind,
    active: ActiveEngine,
    libmpv_path: Option<PathBuf>,
    fallback_reason: Option<String>,
}

impl PlayerRouter {
    /// Probes runtime availability and constructs a pure-native [`PlayerRouter`].
    ///
    /// When `preferred` is [`PlayerEngineKind::Libmpv`], attempts to load and initialize
    /// [`MpvBackend`]; if `libmpv` is not installed yet, records an explicit diagnostic reason
    /// and points to external player hand-off (zero mocks).
    #[must_use]
    pub fn auto_select(preferred: PlayerEngineKind, mpv_config: MpvConfig) -> Self {
        match preferred {
            PlayerEngineKind::Libmpv => match MpvBackend::new(mpv_config) {
                Ok(mpv) => {
                    let libmpv_path = Some(mpv.library_path().to_path_buf());
                    Self {
                        preferred,
                        active: ActiveEngine::Libmpv(Box::new(mpv)),
                        libmpv_path,
                        fallback_reason: None,
                    }
                }
                Err(err) => {
                    let reason = err.to_string();
                    log::info!("libmpv unavailable ({reason}); external hand-off recommended");
                    Self {
                        preferred,
                        active: ActiveEngine::Unavailable {
                            reason: reason.clone(),
                            snapshot: PlaybackSnapshot {
                                engine: PlayerEngineKind::External,
                                ..PlaybackSnapshot::default()
                            },
                        },
                        libmpv_path: None,
                        fallback_reason: Some(reason),
                    }
                }
            },
            PlayerEngineKind::External => {
                let probed = discover_libmpv_library(
                    mpv_config.library_path.as_deref(),
                    mpv_config.packs_dir.as_deref(),
                );
                Self {
                    preferred,
                    active: ActiveEngine::Unavailable {
                        reason: "external desktop player mode selected".to_owned(),
                        snapshot: PlaybackSnapshot {
                            engine: PlayerEngineKind::External,
                            ..PlaybackSnapshot::default()
                        },
                    },
                    libmpv_path: probed,
                    fallback_reason: None,
                }
            }
        }
    }

    /// Returns a structured diagnostic [`EngineStatusReport`] for Settings and CLI `doctor`.
    #[must_use]
    pub fn status_report(&self) -> EngineStatusReport {
        EngineStatusReport {
            preferred: self.preferred,
            active: self.active_engine(),
            libmpv_available: self.libmpv_path.is_some(),
            libmpv_path: self.libmpv_path.clone(),
            fallback_reason: self.fallback_reason.clone(),
            external_players_found: discover_installed_external_players().len(),
        }
    }

    /// Probes system availability without initializing an active playback session (ideal for CLI).
    #[must_use]
    pub fn probe_status(
        preferred: PlayerEngineKind,
        explicit_libmpv: Option<&Path>,
        packs_dir: Option<&Path>,
    ) -> EngineStatusReport {
        let libmpv_path = discover_libmpv_library(explicit_libmpv, packs_dir);
        let libmpv_available = libmpv_path.is_some();
        let (active, fallback_reason) = match preferred {
            PlayerEngineKind::Libmpv if libmpv_available => (PlayerEngineKind::Libmpv, None),
            PlayerEngineKind::Libmpv => (
                PlayerEngineKind::External,
                Some(
                    "libmpv runtime not installed; install libmpv or launch an external player"
                        .to_owned(),
                ),
            ),
            PlayerEngineKind::External => (PlayerEngineKind::External, None),
        };
        EngineStatusReport {
            preferred,
            active,
            libmpv_available,
            libmpv_path,
            fallback_reason,
            external_players_found: discover_installed_external_players().len(),
        }
    }

    /// Returns the currently active [`PlayerEngineKind`].
    #[must_use]
    pub const fn active_engine(&self) -> PlayerEngineKind {
        match &self.active {
            ActiveEngine::Libmpv(_) => PlayerEngineKind::Libmpv,
            ActiveEngine::Unavailable { .. } => PlayerEngineKind::External,
        }
    }

    /// Returns `true` when the live `libmpv` backend is active.
    #[must_use]
    pub const fn is_libmpv_active(&self) -> bool {
        matches!(&self.active, ActiveEngine::Libmpv(_))
    }

    /// Returns the reason fallback occurred, or `None` when running the preferred engine.
    #[must_use]
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    /// Returns mutable access to the active [`MpvBackend`] when `libmpv` is active.
    #[must_use]
    pub fn mpv_mut(&mut self) -> Option<&mut MpvBackend> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => Some(mpv),
            ActiveEngine::Unavailable { .. } => None,
        }
    }

    /// Sets pitch preservation on the active `libmpv` engine.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the change.
    pub fn set_pitch_correction(&mut self, preserve_pitch: bool) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_pitch_correction(preserve_pitch),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Sets loudness normalization on the active `libmpv` engine.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the change.
    pub fn set_loudness_normalization(&mut self, enabled: bool) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_loudness_normalization(enabled),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Enables or disables whole-video looping on the active `libmpv` engine.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the change.
    pub fn set_loop_video(&mut self, enabled: bool) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_loop_video(enabled),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Configures an inclusive A-B loop with an optional finite repeat count.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the loop.
    pub fn set_ab_loop_with_repeats(
        &mut self,
        range: Option<AbLoopRange>,
        repeat_count: Option<u32>,
    ) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_ab_loop_with_repeats(range, repeat_count),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Applies real-time video color and tone filters on the active `libmpv` engine.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the filter update.
    pub fn set_video_filters(&mut self, filters: &VideoFilterSettings) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_video_filters(filters),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Applies horizontal flip and 90-degree rotation on the active `libmpv` engine.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the transform update.
    pub fn set_video_transform(
        &mut self,
        transform: &VideoTransformSettings,
    ) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_video_transform(transform),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Applies volume boost (`1.0x..=10.0x`), bass boost, and limiter controls.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the audio enhancement update.
    pub fn set_audio_enhancement(
        &mut self,
        audio: &AudioEnhancementSettings,
    ) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_audio_enhancement(audio),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Updates adaptive codec preference and high-framerate limiting for subsequent loads.
    pub fn set_stream_preferences(
        &mut self,
        preferred_codec: VideoCodecPreference,
        disable_high_framerate: bool,
    ) {
        if let ActiveEngine::Libmpv(mpv) = &mut self.active {
            mpv.set_stream_preferences(preferred_codec, disable_high_framerate);
        }
    }

    /// Captures a frame-accurate video screenshot to `output_path`.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or screenshot capture fails.
    pub fn capture_screenshot(&mut self, output_path: &Path) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.screenshot_to_file(output_path),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Selects an audio track on the active `libmpv` engine.
    ///
    /// # Errors
    /// Returns [`PlayerError`] if `libmpv` is unavailable or rejects the track selection.
    pub fn select_audio_track(&mut self, track_id: &str) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.select_audio_track(track_id),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    /// Returns the latest Stats for Nerds telemetry from the active engine.
    #[must_use]
    pub fn telemetry(&self) -> PlayerTelemetry {
        match &self.active {
            ActiveEngine::Libmpv(mpv) => mpv.telemetry(),
            ActiveEngine::Unavailable { .. } => PlayerTelemetry {
                engine: PlayerEngineKind::External,
                ..PlayerTelemetry::default()
            },
        }
    }
}

impl PlayerBackend for PlayerRouter {
    fn engine_kind(&self) -> PlayerEngineKind {
        self.active_engine()
    }

    fn capabilities(&self) -> PlayerCapabilities {
        match &self.active {
            ActiveEngine::Libmpv(mpv) => mpv.capabilities(),
            ActiveEngine::Unavailable { .. } => PlayerCapabilities::default(),
        }
    }

    fn snapshot(&self) -> PlaybackSnapshot {
        match &self.active {
            ActiveEngine::Libmpv(mpv) => mpv.snapshot(),
            ActiveEngine::Unavailable { snapshot, .. } => snapshot.clone(),
        }
    }

    fn load(
        &mut self,
        manifest: &StreamManifest,
        start_offset: Duration,
    ) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.load(manifest, start_offset),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn play(&mut self) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.play(),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn pause(&mut self) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.pause(),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn stop(&mut self) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.stop(),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn seek(&mut self, position: Duration) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.seek(position),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_volume(volume),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn set_mute(&mut self, mode: MuteMode) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_mute(mode),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn set_playback_rate(&mut self, rate: f32) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_playback_rate(rate),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn select_quality(&mut self, quality: MediaQuality) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.select_quality(quality),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn select_caption(&mut self, language_code: Option<&str>) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.select_caption(language_code),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }

    fn set_ab_loop(&mut self, range: Option<AbLoopRange>) -> Result<(), PlayerError> {
        match &mut self.active {
            ActiveEngine::Libmpv(mpv) => mpv.set_ab_loop(range),
            ActiveEngine::Unavailable { reason, .. } => {
                Err(PlayerError::EngineUnavailable(reason.clone()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_mode_reports_clean_status_without_requiring_libmpv() {
        let cfg = MpvConfig {
            library_path: Some(PathBuf::from("nonexistent-libmpv-runtime.dll")),
            packs_dir: Some(PathBuf::from("nonexistent-packs-dir")),
            ..MpvConfig::default()
        };
        let mut router = PlayerRouter::auto_select(PlayerEngineKind::External, cfg);
        assert_eq!(router.active_engine(), PlayerEngineKind::External);
        assert!(!router.is_libmpv_active());
        assert!(router.mpv_mut().is_none());

        let report = router.status_report();
        assert_eq!(report.preferred, PlayerEngineKind::External);
        assert_eq!(report.active, PlayerEngineKind::External);
    }
}
