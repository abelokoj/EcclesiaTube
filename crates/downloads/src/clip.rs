//! Lossless A-B video clip and audio snippet exporter powered by `ffmpeg` without shell
//! interpolation.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ecclesia_tube_packs::{BinarySearchPolicy, PackManager};
use serde::{Deserialize, Serialize};

use crate::DownloadError;
use crate::muxer::DownloaderToolchain;

/// Output container and encoding profile for exporting an A-B clip or audio snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClipExportFormat {
    /// Stream-copied video and audio (`-c copy`) for instant lossless clipping.
    #[default]
    LosslessVideo,
    /// Frame-accurate H.264 + AAC re-encoded MP4 clip.
    ReencodedMp4,
    /// Audio-only MP3 snippet (`libmp3lame` 320 kbps).
    AudioMp3,
    /// Audio-only Opus snippet (`libopus` 192 kbps).
    AudioOpus,
    /// Audio-only M4A snippet (`aac` 256 kbps).
    AudioM4a,
}

impl ClipExportFormat {
    /// All supported clip export formats in UI display order.
    pub const ALL: [Self; 5] = [
        Self::LosslessVideo,
        Self::ReencodedMp4,
        Self::AudioMp3,
        Self::AudioOpus,
        Self::AudioM4a,
    ];

    /// Human-readable label shown in clip export dialogs and menus.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::LosslessVideo => "Lossless Video (Stream Copy)",
            Self::ReencodedMp4 => "MP4 Video (H.264 / AAC)",
            Self::AudioMp3 => "MP3 Audio (320 kbps)",
            Self::AudioOpus => "Opus Audio (192 kbps)",
            Self::AudioM4a => "M4A Audio (AAC 256 kbps)",
        }
    }

    /// Default lowercase file extension without leading dot.
    #[must_use]
    pub const fn file_extension(self) -> &'static str {
        match self {
            Self::LosslessVideo | Self::ReencodedMp4 => "mp4",
            Self::AudioMp3 => "mp3",
            Self::AudioOpus => "opus",
            Self::AudioM4a => "m4a",
        }
    }

    /// Returns `true` for audio-only snippet export formats.
    #[must_use]
    pub const fn is_audio_only(self) -> bool {
        matches!(self, Self::AudioMp3 | Self::AudioOpus | Self::AudioM4a)
    }
}

/// Request describing a bounded A-B clip or audio snippet export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipExportRequest {
    /// Primary input media file path or direct stream URL.
    pub input_source: String,
    /// Inclusive clip start timestamp in seconds.
    pub start_secs: f64,
    /// Exclusive clip end timestamp in seconds (must be strictly greater than `start_secs`).
    pub end_secs: f64,
    /// Destination file path written on disk.
    pub output_path: PathBuf,
    /// Target output container and codec profile.
    pub format: ClipExportFormat,
    /// Optional separate audio stream URL or file path for adaptive video+audio sources.
    #[serde(default)]
    pub audio_input_source: Option<String>,
}

/// Summary returned after an A-B clip export completes on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipExportOutcome {
    /// Path to the finalized output file.
    pub output_path: PathBuf,
    /// Final file size in bytes.
    pub bytes_written: u64,
    /// Exported clip duration (`end_secs - start_secs`) in seconds.
    pub duration_secs: f64,
}

/// Discovers an `ffmpeg` executable from managed runtime packs first, then host `PATH`.
#[must_use]
pub fn discover_ffmpeg_binary(packs_dir: Option<&Path>) -> Option<PathBuf> {
    let root = packs_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(PackManager::default_packs_dir);
    DownloaderToolchain::discover(&root, BinarySearchPolicy::PackFirstThenSystem).ffmpeg_path
}

/// Validates `req` and constructs the exact argument vector passed to `ffmpeg`.
///
/// # Errors
/// Returns [`DownloadError::Io`] if timestamps are non-finite, negative, or inverted
/// (`end_secs <= start_secs`), or if input or output paths are empty.
pub fn build_clip_ffmpeg_args(req: &ClipExportRequest) -> Result<Vec<String>, DownloadError> {
    let input = req.input_source.trim();
    if input.is_empty() {
        return Err(DownloadError::Io(
            "clip export input source must not be empty".to_owned(),
        ));
    }
    if !req.start_secs.is_finite() || !req.end_secs.is_finite() {
        return Err(DownloadError::Io(
            "clip export timestamps must be finite numbers".to_owned(),
        ));
    }
    if req.start_secs < 0.0 {
        return Err(DownloadError::Io(
            "clip export start timestamp must be non-negative".to_owned(),
        ));
    }
    if req.end_secs <= req.start_secs {
        return Err(DownloadError::Io(format!(
            "clip export end timestamp ({:.3}s) must be greater than start timestamp ({:.3}s)",
            req.end_secs, req.start_secs
        )));
    }
    if req.output_path.as_os_str().is_empty() {
        return Err(DownloadError::Io(
            "clip export output path must not be empty".to_owned(),
        ));
    }

    let start_arg = format!("{:.3}", req.start_secs);
    let end_arg = format!("{:.3}", req.end_secs);
    let separate_audio = req
        .audio_input_source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut args = vec![
        "-y".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
    ];

    if req.format.is_audio_only() {
        let audio_src = separate_audio.unwrap_or(input);
        args.extend([
            "-ss".to_owned(),
            start_arg,
            "-to".to_owned(),
            end_arg,
            "-i".to_owned(),
            audio_src.to_owned(),
        ]);
    } else if let Some(audio_src) = separate_audio {
        args.extend([
            "-ss".to_owned(),
            start_arg.clone(),
            "-to".to_owned(),
            end_arg.clone(),
            "-i".to_owned(),
            input.to_owned(),
            "-ss".to_owned(),
            start_arg,
            "-to".to_owned(),
            end_arg,
            "-i".to_owned(),
            audio_src.to_owned(),
            "-map".to_owned(),
            "0:v:0".to_owned(),
            "-map".to_owned(),
            "1:a:0".to_owned(),
        ]);
    } else {
        args.extend([
            "-ss".to_owned(),
            start_arg,
            "-to".to_owned(),
            end_arg,
            "-i".to_owned(),
            input.to_owned(),
        ]);
    }

    match req.format {
        ClipExportFormat::LosslessVideo => {
            args.extend([
                "-c".to_owned(),
                "copy".to_owned(),
                "-avoid_negative_ts".to_owned(),
                "make_zero".to_owned(),
                "-movflags".to_owned(),
                "+faststart".to_owned(),
            ]);
        }
        ClipExportFormat::ReencodedMp4 => {
            args.extend([
                "-c:v".to_owned(),
                "libx264".to_owned(),
                "-preset".to_owned(),
                "medium".to_owned(),
                "-crf".to_owned(),
                "18".to_owned(),
                "-pix_fmt".to_owned(),
                "yuv420p".to_owned(),
                "-c:a".to_owned(),
                "aac".to_owned(),
                "-b:a".to_owned(),
                "192k".to_owned(),
                "-movflags".to_owned(),
                "+faststart".to_owned(),
            ]);
        }
        ClipExportFormat::AudioMp3 => {
            args.extend([
                "-vn".to_owned(),
                "-c:a".to_owned(),
                "libmp3lame".to_owned(),
                "-b:a".to_owned(),
                "320k".to_owned(),
            ]);
        }
        ClipExportFormat::AudioOpus => {
            args.extend([
                "-vn".to_owned(),
                "-c:a".to_owned(),
                "libopus".to_owned(),
                "-b:a".to_owned(),
                "192k".to_owned(),
            ]);
        }
        ClipExportFormat::AudioM4a => {
            args.extend([
                "-vn".to_owned(),
                "-c:a".to_owned(),
                "aac".to_owned(),
                "-b:a".to_owned(),
                "256k".to_owned(),
                "-movflags".to_owned(),
                "+faststart".to_owned(),
            ]);
        }
    }

    args.push(req.output_path.to_string_lossy().into_owned());
    Ok(args)
}

/// Exports the requested A-B clip or audio snippet by invoking `ffmpeg_path` directly with
/// structured arguments and zero shell interpolation.
///
/// # Errors
/// Returns [`DownloadError::RuntimeMissing`] if `ffmpeg_path` cannot be found, or
/// [`DownloadError::Io`] on validation, filesystem, or `ffmpeg` execution failure.
pub fn export_ab_clip(
    ffmpeg_path: &Path,
    req: &ClipExportRequest,
) -> Result<ClipExportOutcome, DownloadError> {
    if ffmpeg_path.as_os_str().is_empty() {
        return Err(DownloadError::RuntimeMissing(
            "ffmpeg executable path is required to export A-B clips".to_owned(),
        ));
    }

    let args = build_clip_ffmpeg_args(req)?;
    if let Some(parent) = req.output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| DownloadError::Io(format!("failed to create clip directory: {err}")))?;
    }

    let output = Command::new(ffmpeg_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                DownloadError::RuntimeMissing(format!(
                    "ffmpeg executable not found at {}",
                    ffmpeg_path.display()
                ))
            } else {
                DownloadError::Io(format!("failed to launch ffmpeg for clip export: {err}"))
            }
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(DownloadError::Io(format!(
            "ffmpeg clip export failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }

    let bytes_written = fs::metadata(&req.output_path)
        .map_err(|err| {
            DownloadError::Io(format!(
                "clip output file missing after ffmpeg exited: {err}"
            ))
        })?
        .len();

    Ok(ClipExportOutcome {
        output_path: req.output_path.clone(),
        bytes_written,
        duration_secs: req.end_secs - req.start_secs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ClipExportFormat>();
        assert_send_sync::<ClipExportRequest>();
        assert_send_sync::<ClipExportOutcome>();
    };

    fn sample_request(format: ClipExportFormat) -> ClipExportRequest {
        ClipExportRequest {
            input_source: "https://cdn.example/video.mp4".to_owned(),
            start_secs: 15.25,
            end_secs: 45.75,
            output_path: PathBuf::from(format!("clips/snippet.{}", format.file_extension())),
            format,
            audio_input_source: None,
        }
    }

    #[test]
    fn builds_valid_ffmpeg_args_for_all_five_export_formats() {
        assert_eq!(ClipExportFormat::ALL.len(), 5);
        for fmt in ClipExportFormat::ALL {
            assert!(!fmt.display_name().is_empty());
            assert!(!fmt.file_extension().is_empty());
        }

        let lossless = build_clip_ffmpeg_args(&sample_request(ClipExportFormat::LosslessVideo))
            .expect("lossless args");
        assert!(lossless.contains(&"-y".to_owned()));
        assert!(lossless.contains(&"-ss".to_owned()));
        assert!(lossless.contains(&"15.250".to_owned()));
        assert!(lossless.contains(&"-to".to_owned()));
        assert!(lossless.contains(&"45.750".to_owned()));
        assert!(lossless.contains(&"-c".to_owned()));
        assert!(lossless.contains(&"copy".to_owned()));
        assert!(lossless.contains(&"-movflags".to_owned()));
        assert!(lossless.contains(&"+faststart".to_owned()));

        let reencoded = build_clip_ffmpeg_args(&sample_request(ClipExportFormat::ReencodedMp4))
            .expect("reencoded args");
        assert!(reencoded.contains(&"libx264".to_owned()));
        assert!(reencoded.contains(&"aac".to_owned()));
        assert!(reencoded.contains(&"+faststart".to_owned()));

        let mp3 =
            build_clip_ffmpeg_args(&sample_request(ClipExportFormat::AudioMp3)).expect("mp3 args");
        assert!(mp3.contains(&"-vn".to_owned()));
        assert!(mp3.contains(&"libmp3lame".to_owned()));
        assert_eq!(ClipExportFormat::AudioMp3.file_extension(), "mp3");

        let opus = build_clip_ffmpeg_args(&sample_request(ClipExportFormat::AudioOpus))
            .expect("opus args");
        assert!(opus.contains(&"-vn".to_owned()));
        assert!(opus.contains(&"libopus".to_owned()));
        assert_eq!(ClipExportFormat::AudioOpus.file_extension(), "opus");

        let m4a =
            build_clip_ffmpeg_args(&sample_request(ClipExportFormat::AudioM4a)).expect("m4a args");
        assert!(m4a.contains(&"-vn".to_owned()));
        assert!(m4a.contains(&"aac".to_owned()));
        assert!(m4a.contains(&"+faststart".to_owned()));
        assert_eq!(ClipExportFormat::AudioM4a.file_extension(), "m4a");
    }

    #[test]
    fn maps_separate_audio_track_for_adaptive_clips_and_audio_snippets() {
        let mut video_req = sample_request(ClipExportFormat::LosslessVideo);
        video_req.audio_input_source = Some("https://cdn.example/audio.m4a".to_owned());
        let video_args = build_clip_ffmpeg_args(&video_req).expect("adaptive video args");
        assert!(video_args.contains(&"https://cdn.example/audio.m4a".to_owned()));
        assert!(video_args.contains(&"0:v:0".to_owned()));
        assert!(video_args.contains(&"1:a:0".to_owned()));

        let mut audio_req = sample_request(ClipExportFormat::AudioOpus);
        audio_req.audio_input_source = Some("https://cdn.example/audio.webm".to_owned());
        let audio_args = build_clip_ffmpeg_args(&audio_req).expect("adaptive audio args");
        assert!(audio_args.contains(&"https://cdn.example/audio.webm".to_owned()));
        assert!(!audio_args.contains(&"https://cdn.example/video.mp4".to_owned()));
    }

    #[test]
    fn rejects_invalid_clip_ranges_and_empty_paths() {
        let mut equal_range = sample_request(ClipExportFormat::LosslessVideo);
        equal_range.end_secs = equal_range.start_secs;
        assert!(build_clip_ffmpeg_args(&equal_range).is_err());

        let mut inverted = sample_request(ClipExportFormat::ReencodedMp4);
        inverted.start_secs = 60.0;
        inverted.end_secs = 30.0;
        assert!(build_clip_ffmpeg_args(&inverted).is_err());

        let mut negative = sample_request(ClipExportFormat::AudioMp3);
        negative.start_secs = -1.0;
        assert!(build_clip_ffmpeg_args(&negative).is_err());

        let mut nan_range = sample_request(ClipExportFormat::AudioM4a);
        nan_range.end_secs = f64::NAN;
        assert!(build_clip_ffmpeg_args(&nan_range).is_err());

        let mut empty_in = sample_request(ClipExportFormat::LosslessVideo);
        empty_in.input_source = "   ".to_owned();
        assert!(build_clip_ffmpeg_args(&empty_in).is_err());

        let mut empty_out = sample_request(ClipExportFormat::LosslessVideo);
        empty_out.output_path = PathBuf::new();
        assert!(build_clip_ffmpeg_args(&empty_out).is_err());
    }
}
