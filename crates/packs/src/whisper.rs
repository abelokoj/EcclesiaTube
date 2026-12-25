//! On-demand offline speech-to-text subtitle generation backed by `whisper.cpp` (`whisper-cli`)
//! and local GGML model files.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::TranscriptCue;
use serde::{Deserialize, Serialize};

use crate::discovery::{BinarySearchPolicy, discover_binary};
use crate::error::PackError;
use crate::manifest::RuntimeBinary;

static WHISPER_TEMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Predefined `whisper.cpp` GGML model tiers balancing speed, memory footprint, and accuracy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WhisperModelTier {
    /// Fastest lightweight multilingual model (~75 MB).
    Tiny,
    /// Balanced default multilingual model (~142 MB).
    #[default]
    Base,
    /// Higher accuracy multilingual model (~466 MB).
    Small,
    /// High accuracy multilingual model (~1500 MB).
    Medium,
    /// Fast near-large-v3 multilingual turbo model (~1600 MB).
    LargeV3Turbo,
}

impl WhisperModelTier {
    /// All supported Whisper model tiers ordered from smallest to largest.
    pub const ALL: [Self; 5] = [
        Self::Tiny,
        Self::Base,
        Self::Small,
        Self::Medium,
        Self::LargeV3Turbo,
    ];

    /// Human-readable tier label for Settings and transcription dialogs.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Tiny => "Tiny (Fastest)",
            Self::Base => "Base (Balanced)",
            Self::Small => "Small (Accurate)",
            Self::Medium => "Medium (High Accuracy)",
            Self::LargeV3Turbo => "Large v3 Turbo (Best Quality)",
        }
    }

    /// Canonical GGML model filename distributed by `whisper.cpp`.
    #[must_use]
    pub const fn model_filename(self) -> &'static str {
        match self {
            Self::Tiny => "ggml-tiny.bin",
            Self::Base => "ggml-base.bin",
            Self::Small => "ggml-small.bin",
            Self::Medium => "ggml-medium.bin",
            Self::LargeV3Turbo => "ggml-large-v3-turbo.bin",
        }
    }

    /// Approximate download size in megabytes for UI storage guidance.
    #[must_use]
    pub const fn approx_size_mb(self) -> u32 {
        match self {
            Self::Tiny => 75,
            Self::Base => 142,
            Self::Small => 466,
            Self::Medium => 1500,
            Self::LargeV3Turbo => 1600,
        }
    }

    /// Official upstream HuggingFace URL for the `ggerganov/whisper.cpp` GGML model file.
    #[must_use]
    pub const fn download_url(self) -> &'static str {
        match self {
            Self::Tiny => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
            Self::Base => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
            Self::Small => {
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin"
            }
            Self::Medium => {
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.bin"
            }
            Self::LargeV3Turbo => {
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin"
            }
        }
    }

    const fn english_variant_filename(self) -> Option<&'static str> {
        match self {
            Self::Tiny => Some("ggml-tiny.en.bin"),
            Self::Base => Some("ggml-base.en.bin"),
            Self::Small => Some("ggml-small.en.bin"),
            Self::Medium => Some("ggml-medium.en.bin"),
            Self::LargeV3Turbo => None,
        }
    }
}

/// Discovered offline Whisper executable and locally installed GGML models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhisperStatus {
    /// Path to `whisper-cli` (or `main`) executable, if discovered.
    pub cli_path: Option<PathBuf>,
    /// Installed model tiers paired with their local `.bin` file paths.
    pub installed_models: Vec<(WhisperModelTier, PathBuf)>,
    /// Root packs directory inspected.
    pub packs_dir: PathBuf,
}

impl WhisperStatus {
    /// Returns `true` when both the `whisper-cli` executable and at least one model are installed.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.cli_path.is_some() && !self.installed_models.is_empty()
    }

    /// Looks up the local file path for a specific [`WhisperModelTier`].
    #[must_use]
    pub fn model_path(&self, tier: WhisperModelTier) -> Option<&Path> {
        self.installed_models
            .iter()
            .find(|(t, _)| *t == tier)
            .map(|(_, path)| path.as_path())
    }
}

/// Inspects `packs_dir/offline-transcription/`, installed runtime packs, and `PATH` for the
/// `whisper-cli` executable and locally available `ggml-*.bin` models.
#[must_use]
pub fn inspect_whisper_pack(packs_dir: &Path) -> WhisperStatus {
    let search_roots = [
        packs_dir.join("offline-transcription"),
        packs_dir.join("installed").join("offline-transcription"),
    ];

    let cli_path = search_roots
        .iter()
        .find_map(|dir| find_file_recursive(dir, pack_whisper_cli_candidates(), 3))
        .or_else(|| {
            let installed = packs_dir.join("installed");
            find_file_recursive(&installed, pack_whisper_cli_candidates(), 3)
        })
        .or_else(find_whisper_cli_on_path);

    let mut installed_models = Vec::new();
    for tier in WhisperModelTier::ALL {
        let mut names = vec![tier.model_filename()];
        if let Some(en_name) = tier.english_variant_filename() {
            names.push(en_name);
        }
        let found = search_roots
            .iter()
            .find_map(|dir| find_file_recursive(dir, &names, 3))
            .or_else(|| find_file_recursive(&packs_dir.join("models"), &names, 2));
        if let Some(model_path) = found {
            installed_models.push((tier, model_path));
        }
    }

    WhisperStatus {
        cli_path,
        installed_models,
        packs_dir: packs_dir.to_path_buf(),
    }
}

/// Parses a WebVTT (`HH:MM:SS.mmm` / `MM:SS.mmm`) or SubRip SRT (`HH:MM:SS,mmm`) subtitle
/// document into chronologically sorted [`TranscriptCue`] entries.
#[must_use]
pub fn parse_vtt_or_srt_to_cues(raw: &str) -> Vec<TranscriptCue> {
    let cleaned_bom = raw.trim_start_matches('\u{feff}');
    let normalized = cleaned_bom.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let mut cues = Vec::new();
    let mut idx = 0;

    while idx < lines.len() {
        let line = lines[idx].trim();
        if let Some((start_secs, end_secs)) = parse_timing_line(line) {
            idx += 1;
            let mut text_parts = Vec::new();
            while idx < lines.len() && !lines[idx].trim().is_empty() {
                let cleaned = clean_subtitle_line(lines[idx]);
                if !cleaned.is_empty() {
                    text_parts.push(cleaned);
                }
                idx += 1;
            }
            let text = text_parts.join(" ");
            if !text.is_empty() {
                cues.push(TranscriptCue {
                    start_secs,
                    duration_secs: (end_secs - start_secs).max(0.0),
                    text,
                });
            }
        } else {
            idx += 1;
        }
    }

    cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    cues
}

/// Transcribes `media_path` offline into WebVTT subtitles using the installed `whisper-cli` binary
/// and selected [`WhisperModelTier`].
///
/// When `media_path` is not already a `.wav` file, converts its audio stream to 16 kHz mono PCM
/// WAV inside a temporary directory via `ffmpeg`, runs `whisper-cli -m <model> -f <wav> -ovtt
/// -of <out> [-l <lang>]`, parses the generated `.vtt` into [`TranscriptCue`] entries, and returns
/// `(vtt_path, cues)`.
///
/// # Errors
/// Returns [`PackError::NotInstalled`] when `whisper-cli`, the requested model, or `ffmpeg` (for
/// non-WAV inputs) is missing, [`PackError::Io`] on filesystem errors, or [`PackError::Install`]
/// when `ffmpeg` or `whisper-cli` exits with an error.
pub fn transcribe_media_with_whisper(
    packs_dir: &Path,
    media_path: &Path,
    model_tier: WhisperModelTier,
    language_tag: Option<&str>,
    ffmpeg_path: Option<&Path>,
) -> Result<(PathBuf, Vec<TranscriptCue>), PackError> {
    if !media_path.is_file() {
        return Err(PackError::Install(format!(
            "media file not found for offline transcription: {}",
            media_path.display()
        )));
    }

    let status = inspect_whisper_pack(packs_dir);
    let Some(cli_path) = status.cli_path.as_deref() else {
        return Err(PackError::NotInstalled(format!(
            "whisper-cli executable not found in {}/offline-transcription or PATH",
            packs_dir.display()
        )));
    };
    let Some(model_path) = status.model_path(model_tier) else {
        return Err(PackError::NotInstalled(format!(
            "Whisper model {} ({}) is not installed under {}",
            model_tier.display_name(),
            model_tier.model_filename(),
            packs_dir.display()
        )));
    };

    let _temp_guard: Option<TempDirGuard>;
    let wav_input: PathBuf;
    let is_wav = media_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"));

    if is_wav {
        _temp_guard = None;
        wav_input = media_path.to_path_buf();
    } else {
        let resolved_ffmpeg = ffmpeg_path
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| {
                discover_binary(
                    packs_dir,
                    RuntimeBinary::Ffmpeg,
                    BinarySearchPolicy::PackFirstThenSystem,
                )
                .map(|b| b.path)
            });
        let Some(ffmpeg_bin) = resolved_ffmpeg else {
            return Err(PackError::NotInstalled(
                "ffmpeg is required to convert non-WAV media to 16 kHz mono WAV for Whisper"
                    .to_owned(),
            ));
        };

        let temp_dir = create_whisper_temp_dir()?;
        let converted_wav = temp_dir.path.join("input_16k_mono.wav");
        convert_to_whisper_wav(&ffmpeg_bin, media_path, &converted_wav)?;
        wav_input = converted_wav;
        _temp_guard = Some(temp_dir);
    }

    let out_prefix = compute_vtt_output_prefix(media_path);
    let mut vtt_os = out_prefix.as_os_str().to_os_string();
    vtt_os.push(".vtt");
    let vtt_path = PathBuf::from(vtt_os);

    let mut args = vec![
        "-m".to_owned(),
        model_path.to_string_lossy().into_owned(),
        "-f".to_owned(),
        wav_input.to_string_lossy().into_owned(),
        "-ovtt".to_owned(),
        "-of".to_owned(),
        out_prefix.to_string_lossy().into_owned(),
    ];
    if let Some(lang) = language_tag.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("-l".to_owned());
        args.push(lang.to_owned());
    }

    let output = Command::new(cli_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PackError::Install(format!(
            "whisper-cli failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }

    let vtt_text = fs::read_to_string(&vtt_path)?;
    let cues = parse_vtt_or_srt_to_cues(&vtt_text);
    Ok((vtt_path, cues))
}

fn convert_to_whisper_wav(
    ffmpeg_bin: &Path,
    media_path: &Path,
    output_wav: &Path,
) -> Result<(), PackError> {
    let output = Command::new(ffmpeg_bin)
        .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(media_path)
        .args(["-vn", "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"])
        .arg(output_wav)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PackError::Install(format!(
            "ffmpeg audio conversion for Whisper failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(())
}

fn compute_vtt_output_prefix(media_path: &Path) -> PathBuf {
    let stem = media_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("transcript");
    if let Some(parent) = media_path.parent()
        && !parent.as_os_str().is_empty()
    {
        return parent.join(stem);
    }
    env::temp_dir().join(format!("{stem}-{}", next_temp_nonce()))
}

struct TempDirGuard {
    path: PathBuf,
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn create_whisper_temp_dir() -> Result<TempDirGuard, PackError> {
    let pid = std::process::id();
    let nonce = next_temp_nonce();
    let path = env::temp_dir().join(format!("ecclesiatube-whisper-{pid}-{nonce}"));
    fs::create_dir_all(&path)?;
    Ok(TempDirGuard { path })
}

fn next_temp_nonce() -> u64 {
    let seq = WHISPER_TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::from(d.subsec_nanos()));
    (nanos << 16) ^ seq
}

const fn pack_whisper_cli_candidates() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["whisper-cli.exe", "whisper-cli", "main.exe"]
    }
    #[cfg(not(target_os = "windows"))]
    {
        &["whisper-cli", "whisper-cli.exe", "main", "main.exe"]
    }
}

const fn path_whisper_cli_candidates() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["whisper-cli.exe"]
    }
    #[cfg(not(target_os = "windows"))]
    {
        &["whisper-cli"]
    }
}

fn find_whisper_cli_on_path() -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        for candidate in path_whisper_cli_candidates() {
            let full = dir.join(candidate);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

fn find_file_recursive(dir: &Path, candidates: &[&str], max_depth: usize) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    for candidate in candidates {
        let full = dir.join(candidate);
        if full.is_file() {
            return Some(full);
        }
    }
    if max_depth == 0 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    subdirs.sort();
    for sub in subdirs {
        if let Some(found) = find_file_recursive(&sub, candidates, max_depth - 1) {
            return Some(found);
        }
    }
    None
}

fn parse_timing_line(line: &str) -> Option<(f64, f64)> {
    let (lhs, rhs) = line.split_once("-->")?;
    let start = parse_subtitle_timestamp(lhs.trim())?;
    let end_token = rhs.split_whitespace().next()?;
    let end = parse_subtitle_timestamp(end_token)?;
    Some((start, end))
}

fn parse_subtitle_timestamp(token: &str) -> Option<f64> {
    let normalized = token.trim().replace(',', ".");
    let parts: Vec<&str> = normalized.split(':').collect();
    match parts.as_slice() {
        [mm, ss] => {
            let m: f64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            if m.is_finite() && s.is_finite() && m >= 0.0 && s >= 0.0 {
                Some(m * 60.0 + s)
            } else {
                None
            }
        }
        [hh, mm, ss] => {
            let h: f64 = hh.parse().ok()?;
            let m: f64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            if h.is_finite() && m.is_finite() && s.is_finite() && h >= 0.0 && m >= 0.0 && s >= 0.0 {
                Some(h * 3600.0 + m * 60.0 + s)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn clean_subtitle_line(raw: &str) -> String {
    let mut stripped = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }
    stripped
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<WhisperModelTier>();
        assert_send_sync::<WhisperStatus>();
    };

    #[test]
    fn whisper_model_tiers_expose_valid_metadata_and_official_urls() {
        assert_eq!(WhisperModelTier::ALL.len(), 5);
        for tier in WhisperModelTier::ALL {
            assert!(!tier.display_name().is_empty());
            assert!(tier.model_filename().starts_with("ggml-"));
            assert!(tier.model_filename().ends_with(".bin"));
            assert!(tier.approx_size_mb() > 0);
            assert!(
                tier.download_url()
                    .starts_with("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/")
            );
            assert!(tier.download_url().ends_with(tier.model_filename()));
        }
        assert_eq!(
            WhisperModelTier::LargeV3Turbo.model_filename(),
            "ggml-large-v3-turbo.bin"
        );
    }

    #[test]
    fn parses_webvtt_and_srt_subtitles_into_transcript_cues() {
        let vtt = "\u{feff}WEBVTT\n\nNOTE generated offline\n\n00:00:01.500 --> 00:00:04.250 align:start\n<i>Hello</i> &amp; welcome\nto <b>Ecclesia Tube</b>.\n\n01:02.000 --> 01:05.500\nSecond cue line.\n";
        let vtt_cues = parse_vtt_or_srt_to_cues(vtt);
        assert_eq!(vtt_cues.len(), 2);
        assert!((vtt_cues[0].start_secs - 1.5).abs() < 1e-6);
        assert!((vtt_cues[0].duration_secs - 2.75).abs() < 1e-6);
        assert_eq!(vtt_cues[0].text, "Hello & welcome to Ecclesia Tube.");
        assert!((vtt_cues[1].start_secs - 62.0).abs() < 1e-6);
        assert!((vtt_cues[1].duration_secs - 3.5).abs() < 1e-6);
        assert_eq!(vtt_cues[1].text, "Second cue line.");

        let srt = "1\r\n00:00:00,250 --> 00:00:03,000\r\nFirst SRT line\r\n\r\n2\r\n01:00:05,500 --> 01:00:08,000\r\nHour mark &quot;quote&quot;\r\n";
        let srt_cues = parse_vtt_or_srt_to_cues(srt);
        assert_eq!(srt_cues.len(), 2);
        assert!((srt_cues[0].start_secs - 0.25).abs() < 1e-6);
        assert!((srt_cues[0].duration_secs - 2.75).abs() < 1e-6);
        assert_eq!(srt_cues[0].text, "First SRT line");
        assert!((srt_cues[1].start_secs - 3605.5).abs() < 1e-6);
        assert!((srt_cues[1].duration_secs - 2.5).abs() < 1e-6);
        assert_eq!(srt_cues[1].text, "Hour mark \"quote\"");
    }

    #[test]
    fn inspects_whisper_pack_directory_for_cli_and_ggml_models() {
        let dir = TempDir::new().expect("tempdir");
        let whisper_dir = dir.path().join("offline-transcription");
        let models_dir = whisper_dir.join("models");
        fs::create_dir_all(&models_dir).expect("create models dir");

        let cli_file = whisper_dir.join("whisper-cli.exe");
        let base_model = models_dir.join("ggml-base.bin");
        let turbo_model = models_dir.join("ggml-large-v3-turbo.bin");
        fs::write(&cli_file, b"fake-cli").expect("write cli");
        fs::write(&base_model, b"fake-base").expect("write base model");
        fs::write(&turbo_model, b"fake-turbo").expect("write turbo model");

        let status = inspect_whisper_pack(dir.path());
        assert_eq!(status.packs_dir, dir.path());
        assert_eq!(status.cli_path.as_deref(), Some(cli_file.as_path()));
        assert!(status.is_ready());
        assert_eq!(status.installed_models.len(), 2);
        assert_eq!(
            status.model_path(WhisperModelTier::Base),
            Some(base_model.as_path())
        );
        assert_eq!(
            status.model_path(WhisperModelTier::LargeV3Turbo),
            Some(turbo_model.as_path())
        );
        assert_eq!(status.model_path(WhisperModelTier::Tiny), None);
    }
}
