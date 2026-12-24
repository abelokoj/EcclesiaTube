//! Cross-platform OS media controls wrapper over `souvlaki`
//! (Windows SMTC, macOS Now Playing, Linux MPRIS2).

use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use ecclesia_tube_core::{PlaybackSnapshot, PlaybackState};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};

use crate::PlatformError;

/// Metadata pushed to OS media controls (Windows SMTC, macOS Now Playing, Linux MPRIS2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsMediaMetadata {
    /// Active video title.
    pub title: String,
    /// Uploader channel name.
    pub artist: String,
    /// Optional thumbnail URL.
    pub cover_url: Option<String>,
    /// Total duration in seconds, if known.
    pub duration_secs: Option<u64>,
}

/// Explicit playback state published to OS media transport controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsMediaPlayback {
    /// Playback is idle or stopped.
    Stopped,
    /// Media is actively playing at an optional timestamp.
    Playing {
        /// Current playback position, if known.
        position: Option<Duration>,
    },
    /// Media is paused at an optional timestamp.
    Paused {
        /// Current playback position, if known.
        position: Option<Duration>,
    },
}

/// Normalized transport command received from OS hardware media keys or lock-screen controls.
#[derive(Debug, Clone, PartialEq)]
pub enum OsMediaCommand {
    /// Resume or start playback.
    Play,
    /// Pause playback.
    Pause,
    /// Toggle play/pause.
    Toggle,
    /// Stop playback.
    Stop,
    /// Advance to next item in queue or playlist.
    Next,
    /// Return to previous item in queue or restart current video.
    Previous,
    /// Step forward by the user's configured seek interval.
    SeekForward,
    /// Step backward by the user's configured seek interval.
    SeekBackward,
    /// Relative seek offset in signed seconds.
    SeekBySecs(i64),
    /// Seek directly to an absolute timestamp.
    SetPosition(Duration),
    /// Adjust linear volume (`0.0..=1.0`).
    SetVolume(f64),
    /// Open an external URI requested by the desktop environment.
    OpenUri(String),
    /// Bring the main desktop window to the foreground.
    Raise,
    /// Request graceful application exit.
    Quit,
}

/// Converts [`OsMediaMetadata`] into a [`souvlaki::MediaMetadata`] borrowed view.
#[must_use]
pub fn to_souvlaki_metadata(meta: &OsMediaMetadata) -> MediaMetadata<'_> {
    MediaMetadata {
        title: Some(meta.title.as_str()),
        artist: Some(meta.artist.as_str()),
        album: Some("Ecclesia Tube"),
        cover_url: meta.cover_url.as_deref(),
        duration: meta.duration_secs.map(Duration::from_secs),
    }
}

/// Converts a raw [`souvlaki::MediaControlEvent`] into an [`OsMediaCommand`].
#[must_use]
pub fn map_souvlaki_event(event: MediaControlEvent) -> Option<OsMediaCommand> {
    match event {
        MediaControlEvent::Play => Some(OsMediaCommand::Play),
        MediaControlEvent::Pause => Some(OsMediaCommand::Pause),
        MediaControlEvent::Toggle => Some(OsMediaCommand::Toggle),
        MediaControlEvent::Stop => Some(OsMediaCommand::Stop),
        MediaControlEvent::Next => Some(OsMediaCommand::Next),
        MediaControlEvent::Previous => Some(OsMediaCommand::Previous),
        MediaControlEvent::Seek(SeekDirection::Forward) => Some(OsMediaCommand::SeekForward),
        MediaControlEvent::Seek(SeekDirection::Backward) => Some(OsMediaCommand::SeekBackward),
        MediaControlEvent::SeekBy(direction, delta) => {
            let secs = i64::try_from(delta.as_secs()).unwrap_or(i64::MAX);
            let signed = match direction {
                SeekDirection::Forward => secs,
                SeekDirection::Backward => -secs,
            };
            Some(OsMediaCommand::SeekBySecs(signed))
        }
        MediaControlEvent::SetPosition(MediaPosition(pos)) => {
            Some(OsMediaCommand::SetPosition(pos))
        }
        MediaControlEvent::SetVolume(vol) if vol.is_finite() => {
            Some(OsMediaCommand::SetVolume(vol.clamp(0.0, 1.0)))
        }
        MediaControlEvent::OpenUri(uri) => Some(OsMediaCommand::OpenUri(uri)),
        MediaControlEvent::Raise => Some(OsMediaCommand::Raise),
        MediaControlEvent::Quit => Some(OsMediaCommand::Quit),
        _ => None,
    }
}

/// Active OS media controls bridge (Windows SMTC, macOS Now Playing, Linux MPRIS2).
pub struct OsMediaController {
    controls: MediaControls,
}

impl std::fmt::Debug for OsMediaController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OsMediaController").finish_non_exhaustive()
    }
}

impl OsMediaController {
    /// Initializes OS media controls and attaches a channel receiving hardware media-key commands.
    ///
    /// On Windows, `hwnd` must be a valid non-null top-level `HWND` belonging to this process; on
    /// macOS and Linux, pass `None`.
    ///
    /// # Errors
    /// Returns [`PlatformError::MediaControlsUnavailable`] if `hwnd` is missing/null on Windows or
    /// if the platform media transport service rejects initialization.
    pub fn new(
        hwnd: Option<*mut c_void>,
    ) -> Result<(Self, Receiver<OsMediaCommand>), PlatformError> {
        #[cfg(target_os = "windows")]
        let checked_hwnd = match hwnd {
            Some(ptr) if !ptr.is_null() => Some(ptr),
            _ => {
                return Err(PlatformError::MediaControlsUnavailable(
                    "Windows SMTC requires a non-null HWND".to_owned(),
                ));
            }
        };

        #[cfg(not(target_os = "windows"))]
        let checked_hwnd = hwnd;

        let config = PlatformConfig {
            display_name: "Ecclesia Tube",
            dbus_name: "ecclesiatube",
            hwnd: checked_hwnd,
        };

        let mut controls = MediaControls::new(config)
            .map_err(|err| PlatformError::MediaControlsUnavailable(err.to_string()))?;

        let (tx, rx) = mpsc::channel();
        controls
            .attach(move |event| {
                if let Some(cmd) = map_souvlaki_event(event) {
                    let _ = tx.send(cmd);
                }
            })
            .map_err(|err| PlatformError::MediaControlsUnavailable(err.to_string()))?;

        Ok((Self { controls }, rx))
    }

    /// Publishes track metadata (title, channel artist, thumbnail URL, duration) to the OS.
    ///
    /// # Errors
    /// Returns [`PlatformError::MediaControlsUnavailable`] if the OS rejects the metadata update.
    pub fn set_metadata(&mut self, metadata: &OsMediaMetadata) -> Result<(), PlatformError> {
        self.controls
            .set_metadata(to_souvlaki_metadata(metadata))
            .map_err(|err| PlatformError::MediaControlsUnavailable(err.to_string()))
    }

    /// Publishes the current playback state and timeline position to the OS.
    ///
    /// # Errors
    /// Returns [`PlatformError::MediaControlsUnavailable`] if the OS rejects the playback update.
    pub fn set_playback(&mut self, playback: OsMediaPlayback) -> Result<(), PlatformError> {
        let mapped = match playback {
            OsMediaPlayback::Stopped => MediaPlayback::Stopped,
            OsMediaPlayback::Playing { position } => MediaPlayback::Playing {
                progress: position.map(MediaPosition),
            },
            OsMediaPlayback::Paused { position } => MediaPlayback::Paused {
                progress: position.map(MediaPosition),
            },
        };
        self.controls
            .set_playback(mapped)
            .map_err(|err| PlatformError::MediaControlsUnavailable(err.to_string()))
    }

    /// Synchronizes OS playback state directly from a canonical [`PlaybackSnapshot`].
    ///
    /// # Errors
    /// Returns [`PlatformError::MediaControlsUnavailable`] if updating OS state fails.
    pub fn sync_from_snapshot(&mut self, snapshot: &PlaybackSnapshot) -> Result<(), PlatformError> {
        let pos = if snapshot.position_secs.is_finite() && snapshot.position_secs >= 0.0 {
            Some(Duration::from_secs_f64(snapshot.position_secs))
        } else {
            None
        };
        let state = match snapshot.state {
            PlaybackState::Playing => OsMediaPlayback::Playing { position: pos },
            PlaybackState::Paused | PlaybackState::Buffering => {
                OsMediaPlayback::Paused { position: pos }
            }
            PlaybackState::Idle | PlaybackState::Ended | PlaybackState::Failed => {
                OsMediaPlayback::Stopped
            }
        };
        self.set_playback(state)
    }

    /// Detaches the media transport handler and disables OS media overlay controls.
    ///
    /// # Errors
    /// Returns [`PlatformError::MediaControlsUnavailable`] if detachment fails.
    pub fn detach(&mut self) -> Result<(), PlatformError> {
        self.controls
            .detach()
            .map_err(|err| PlatformError::MediaControlsUnavailable(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_standard_souvlaki_transport_events() {
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::Play),
            Some(OsMediaCommand::Play)
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::Pause),
            Some(OsMediaCommand::Pause)
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::Toggle),
            Some(OsMediaCommand::Toggle)
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::Stop),
            Some(OsMediaCommand::Stop)
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::Next),
            Some(OsMediaCommand::Next)
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::Previous),
            Some(OsMediaCommand::Previous)
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::Seek(SeekDirection::Forward)),
            Some(OsMediaCommand::SeekForward)
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::SeekBy(
                SeekDirection::Backward,
                Duration::from_secs(10)
            )),
            Some(OsMediaCommand::SeekBySecs(-10))
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::SetPosition(MediaPosition(
                Duration::from_secs(95)
            ))),
            Some(OsMediaCommand::SetPosition(Duration::from_secs(95)))
        );
        assert_eq!(
            map_souvlaki_event(MediaControlEvent::SetVolume(1.5)),
            Some(OsMediaCommand::SetVolume(1.0))
        );
    }

    #[test]
    fn metadata_view_sets_album_to_ecclesia_tube() {
        let meta = OsMediaMetadata {
            title: "DirectComposition Architecture".to_owned(),
            artist: "Systems Channel".to_owned(),
            cover_url: Some("https://example.invalid/thumb.jpg".to_owned()),
            duration_secs: Some(612),
        };
        let view = to_souvlaki_metadata(&meta);
        assert_eq!(view.title, Some("DirectComposition Architecture"));
        assert_eq!(view.artist, Some("Systems Channel"));
        assert_eq!(view.album, Some("Ecclesia Tube"));
        assert_eq!(view.duration, Some(Duration::from_secs(612)));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_null_or_missing_hwnd_without_panicking() {
        assert!(OsMediaController::new(None).is_err());
        assert!(OsMediaController::new(Some(std::ptr::null_mut())).is_err());
    }
}
