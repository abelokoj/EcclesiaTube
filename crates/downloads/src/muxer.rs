//! Safe `ffmpeg` stream muxing and `yt-dlp` fallback download pipeline without shell interpolation.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};

use ecclesia_tube_core::{DownloadKind, MediaQuality, VideoId};
use ecclesia_tube_packs::{BinarySearchPolicy, RuntimeBinary, discover_binary};

use crate::DownloadError;
use crate::transfer::{SIGNAL_CANCELLED, SIGNAL_PAUSED};

/// Discovered optional downloader tool binaries (`yt-dlp` and `ffmpeg`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DownloaderToolchain {
    /// Path to `yt-dlp` executable, if installed or on `PATH`.
    pub yt_dlp_path: Option<PathBuf>,
    /// Path to `ffmpeg` executable, if installed or on `PATH`.
    pub ffmpeg_path: Option<PathBuf>,
}

impl DownloaderToolchain {
    /// Auto-discovers `yt-dlp` and `ffmpeg` from managed runtime packs first, then system `PATH`.
    #[must_use]
    pub fn discover(packs_root: &Path, policy: BinarySearchPolicy) -> Self {
        let yt_dlp_path = discover_binary(packs_root, RuntimeBinary::YtDlp, policy).map(|b| b.path);
        let ffmpeg_path =
            discover_binary(packs_root, RuntimeBinary::Ffmpeg, policy).map(|b| b.path);
        Self {
            yt_dlp_path,
            ffmpeg_path,
        }
    }
}

/// Sidecar artifacts requested alongside a primary download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SidecarPolicy {
    /// Download caption/subtitle sidecar file when available.
    pub include_captions: bool,
    /// Download thumbnail image sidecar file when available.
    pub include_thumbnail: bool,
}

/// Builds the argument vector for muxing separate video and audio files via `ffmpeg`.
#[must_use]
pub fn build_ffmpeg_mux_args(
    video_input: &Path,
    audio_input: &Path,
    output_path: &Path,
) -> Vec<String> {
    vec![
        "-y".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-i".to_owned(),
        video_input.to_string_lossy().into_owned(),
        "-i".to_owned(),
        audio_input.to_string_lossy().into_owned(),
        "-c".to_owned(),
        "copy".to_owned(),
        "-movflags".to_owned(),
        "+faststart".to_owned(),
        output_path.to_string_lossy().into_owned(),
    ]
}

/// Muxes separate downloaded video and audio stream files into `output_path` via `ffmpeg`.
///
/// # Errors
/// Returns [`DownloadError::RuntimeMissing`] if `ffmpeg` is missing or [`DownloadError::Io`] if
/// muxing fails.
pub fn mux_video_and_audio(
    ffmpeg_path: Option<&Path>,
    video_input: &Path,
    audio_input: &Path,
    output_path: &Path,
) -> Result<(), DownloadError> {
    let Some(ffmpeg) = ffmpeg_path else {
        return Err(DownloadError::RuntimeMissing(
            "ffmpeg is required to mux adaptive video and audio streams".to_owned(),
        ));
    };

    let args = build_ffmpeg_mux_args(video_input, audio_input, output_path);
    let output = Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| DownloadError::Io(format!("failed to launch ffmpeg: {err}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(DownloadError::Io(format!(
            "ffmpeg mux failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(())
}

/// Builds the safe `yt-dlp` CLI argument list for downloading `video_id` directly into
/// `output_path`.
#[must_use]
pub fn build_ytdlp_download_args(
    video_id: &VideoId,
    kind: DownloadKind,
    quality: MediaQuality,
    output_path: &Path,
    ffmpeg_path: Option<&Path>,
    sidecars: SidecarPolicy,
    proxy_url: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        "--no-playlist".to_owned(),
        "--newline".to_owned(),
        "--continue".to_owned(),
        "--no-warnings".to_owned(),
        "--progress-template".to_owned(),
        "download:%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.speed)s|%(progress.eta)s".to_owned(),
    ];

    if let Some(ffmpeg) = ffmpeg_path {
        args.push("--ffmpeg-location".to_owned());
        args.push(ffmpeg.to_string_lossy().into_owned());
    }

    if let Some(proxy) = proxy_url
        && !proxy.trim().is_empty()
    {
        args.push("--proxy".to_owned());
        args.push(proxy.trim().to_owned());
    }

    match kind {
        DownloadKind::VideoAndAudio => {
            args.push("-f".to_owned());
            args.push(ytdlp_format_selector(quality));
            args.push("--merge-output-format".to_owned());
            args.push("mp4".to_owned());
        }
        DownloadKind::AudioOnly => {
            args.push("-f".to_owned());
            args.push("bestaudio/best".to_owned());
            args.push("-x".to_owned());
            args.push("--audio-format".to_owned());
            args.push("m4a".to_owned());
        }
        DownloadKind::SubtitlesOnly => {
            args.push("--skip-download".to_owned());
            args.push("--write-subs".to_owned());
            args.push("--write-auto-subs".to_owned());
            args.push("--sub-format".to_owned());
            args.push("vtt".to_owned());
        }
    }

    if sidecars.include_captions && kind != DownloadKind::SubtitlesOnly {
        args.push("--write-subs".to_owned());
        args.push("--sub-format".to_owned());
        args.push("vtt".to_owned());
    }
    if sidecars.include_thumbnail {
        args.push("--write-thumbnail".to_owned());
    }

    args.push("-o".to_owned());
    args.push(output_path.to_string_lossy().into_owned());
    args.push("--".to_owned());
    args.push(format!(
        "https://www.youtube.com/watch?v={}",
        video_id.as_str()
    ));
    args
}

/// Parsed single progress line from `yt-dlp --progress-template`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YtDlpProgressLine {
    /// Bytes downloaded so far.
    pub downloaded_bytes: u64,
    /// Total expected bytes, if known.
    pub total_bytes: Option<u64>,
    /// Current transfer rate in bytes per second.
    pub bytes_per_sec: u64,
    /// Estimated remaining seconds, if known.
    pub eta_secs: Option<u64>,
}

/// Parses a `yt-dlp` template line formatted as `downloaded|total|speed|eta`.
#[must_use]
pub fn parse_ytdlp_progress_line(line: &str) -> Option<YtDlpProgressLine> {
    let trimmed = line.trim();
    let mut parts = trimmed.split('|');
    let downloaded_raw = parts.next()?;
    let total_raw = parts.next()?;
    let speed_raw = parts.next()?;
    let eta_raw = parts.next()?;

    let downloaded_bytes = parse_optional_u64(downloaded_raw)?;
    let total_bytes = parse_optional_u64(total_raw);
    let bytes_per_sec = parse_optional_u64(speed_raw).unwrap_or(0);
    let eta_secs = parse_optional_u64(eta_raw);

    Some(YtDlpProgressLine {
        downloaded_bytes,
        total_bytes,
        bytes_per_sec,
        eta_secs,
    })
}

/// Parameters for invoking `yt-dlp` on a single video download job.
pub(crate) struct YtDlpRunParams<'a> {
    pub(crate) video_id: &'a VideoId,
    pub(crate) kind: DownloadKind,
    pub(crate) quality: MediaQuality,
    pub(crate) output_path: &'a Path,
    pub(crate) sidecars: SidecarPolicy,
    pub(crate) proxy_url: Option<&'a str>,
}

/// Executes `yt-dlp` safely with progress parsing and cooperative pause/cancel termination.
pub(crate) fn run_ytdlp_download(
    toolchain: &DownloaderToolchain,
    params: &YtDlpRunParams<'_>,
    signal: &AtomicU8,
    mut on_progress: impl FnMut(YtDlpProgressLine),
) -> Result<YtDlpRunOutcome, DownloadError> {
    let Some(ref yt_dlp) = toolchain.yt_dlp_path else {
        return Err(DownloadError::RuntimeMissing(
            "yt-dlp runtime pack is not installed".to_owned(),
        ));
    };

    let args = build_ytdlp_download_args(
        params.video_id,
        params.kind,
        params.quality,
        params.output_path,
        toolchain.ffmpeg_path.as_deref(),
        params.sidecars,
        params.proxy_url,
    );

    let mut child = Command::new(yt_dlp)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| DownloadError::Io(format!("failed to launch yt-dlp: {err}")))?;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let state = signal.load(Ordering::Acquire);
            if state == SIGNAL_CANCELLED {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(YtDlpRunOutcome::Cancelled);
            }
            if state == SIGNAL_PAUSED {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(YtDlpRunOutcome::Paused);
            }
            if let Some(progress) = parse_ytdlp_progress_line(&line) {
                on_progress(progress);
            }
        }
    }

    let status = child
        .wait()
        .map_err(|err| DownloadError::Io(format!("failed waiting on yt-dlp: {err}")))?;

    match signal.load(Ordering::Acquire) {
        SIGNAL_CANCELLED => return Ok(YtDlpRunOutcome::Cancelled),
        SIGNAL_PAUSED => return Ok(YtDlpRunOutcome::Paused),
        _ => {}
    }

    if !status.success() {
        return Err(DownloadError::Io(format!(
            "yt-dlp exited with status {status}"
        )));
    }
    Ok(YtDlpRunOutcome::Completed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum YtDlpRunOutcome {
    Completed,
    Paused,
    Cancelled,
}

fn ytdlp_format_selector(quality: MediaQuality) -> String {
    match quality {
        MediaQuality::Auto => "bestvideo+bestaudio/best".to_owned(),
        MediaQuality::P144 => "bestvideo[height<=144]+bestaudio/best[height<=144]".to_owned(),
        MediaQuality::P240 => "bestvideo[height<=240]+bestaudio/best[height<=240]".to_owned(),
        MediaQuality::P360 => "bestvideo[height<=360]+bestaudio/best[height<=360]".to_owned(),
        MediaQuality::P480 => "bestvideo[height<=480]+bestaudio/best[height<=480]".to_owned(),
        MediaQuality::P720 => "bestvideo[height<=720]+bestaudio/best[height<=720]".to_owned(),
        MediaQuality::P1080 => "bestvideo[height<=1080]+bestaudio/best[height<=1080]".to_owned(),
        MediaQuality::P1440 => "bestvideo[height<=1440]+bestaudio/best[height<=1440]".to_owned(),
        MediaQuality::P2160 => "bestvideo[height<=2160]+bestaudio/best[height<=2160]".to_owned(),
    }
}

fn parse_optional_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "NA" || trimmed == "None" {
        return None;
    }
    trimmed.parse::<u64>().ok().or_else(|| {
        trimmed
            .parse::<f64>()
            .ok()
            .filter(|v| *v >= 0.0)
            .map(|v| v as u64)
    })
}
