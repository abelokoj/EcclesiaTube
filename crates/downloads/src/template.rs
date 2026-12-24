//! Safe cross-platform filename template formatting and path sanitization.

use std::path::{Path, PathBuf};

use ecclesia_tube_core::{DownloadKind, MediaQuality, VideoId};

/// Maximum length in Unicode scalar values for a generated filename stem.
const MAX_STEM_CHARS: usize = 160;

/// Default filename template used when no custom template is configured.
pub const DEFAULT_FILENAME_TEMPLATE: &str = "{title} [{id}].{ext}";

/// Metadata inputs interpolated into a filename template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilenameContext<'a> {
    /// Video identifier (`{id}`).
    pub video_id: &'a VideoId,
    /// Video title (`{title}`).
    pub title: &'a str,
    /// Optional uploader channel name (`{channel}`).
    pub channel_name: Option<&'a str>,
    /// Requested media container kind (`{kind}`).
    pub kind: DownloadKind,
    /// Requested resolution tier (`{quality}`).
    pub quality: MediaQuality,
    /// Output file extension without leading dot (`{ext}`).
    pub extension: &'a str,
}

/// Formats `template` with sanitized metadata tokens and resolves the final path under `output_dir`.
///
/// Guarantees the returned filename contains no directory separators, traversal segments,
/// control characters, Windows reserved device names, or trailing dots/spaces.
#[must_use]
pub fn format_output_path(
    output_dir: &Path,
    template: Option<&str>,
    ctx: &FilenameContext<'_>,
) -> PathBuf {
    let filename = format_filename(template, ctx);
    output_dir.join(filename)
}

/// Formats a safe single-component filename from `template` and `ctx`.
#[must_use]
pub fn format_filename(template: Option<&str>, ctx: &FilenameContext<'_>) -> String {
    let raw_tpl = template
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_FILENAME_TEMPLATE);

    let clean_title = sanitize_component(ctx.title, "video");
    let clean_channel = sanitize_component(ctx.channel_name.unwrap_or("channel"), "channel");
    let clean_id = sanitize_component(ctx.video_id.as_str(), "media");
    let clean_ext = sanitize_extension(ctx.extension);
    let quality_label = quality_token(ctx.quality);
    let kind_label = kind_token(ctx.kind);

    let expanded = raw_tpl
        .replace("{title}", &clean_title)
        .replace("{channel}", &clean_channel)
        .replace("{id}", &clean_id)
        .replace("{quality}", quality_label)
        .replace("{kind}", kind_label)
        .replace("{ext}", &clean_ext);

    let (stem_raw, ext_part) = match expanded.rsplit_once('.') {
        Some((stem, ext)) if !ext.is_empty() && ext.len() <= 10 => (stem, sanitize_extension(ext)),
        _ => (expanded.as_str(), clean_ext),
    };

    let stem = truncate_chars(&sanitize_component(stem_raw, &clean_id), MAX_STEM_CHARS);
    let guarded_stem = guard_reserved_name(&stem);
    format!("{guarded_stem}.{ext_part}")
}

/// Returns the default file extension for a [`DownloadKind`].
#[must_use]
pub const fn default_extension_for_kind(kind: DownloadKind) -> &'static str {
    match kind {
        DownloadKind::VideoAndAudio => "mp4",
        DownloadKind::AudioOnly => "m4a",
        DownloadKind::SubtitlesOnly => "vtt",
    }
}

/// Sanitizes an arbitrary string into a safe single path segment.
#[must_use]
pub fn sanitize_component(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;

    for ch in raw.chars() {
        let forbidden = matches!(
            ch,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'
        ) || ch.is_control();
        if forbidden {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }

    while out.contains("..") {
        out = out.replace("..", " ");
    }
    let normalized = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = normalized.trim_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed == "." {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn sanitize_extension(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(10)
        .collect();
    if cleaned.is_empty() {
        "bin".to_owned()
    } else {
        cleaned
    }
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let truncated: String = value.chars().take(max_chars).collect();
    let trimmed = truncated.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        "media".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn guard_reserved_name(stem: &str) -> String {
    let first = stem.split('.').next().unwrap_or(stem).trim();
    let reserved = matches!(
        first.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        format!("_{stem}")
    } else {
        stem.to_owned()
    }
}

const fn quality_token(quality: MediaQuality) -> &'static str {
    match quality {
        MediaQuality::Auto => "auto",
        MediaQuality::P144 => "144p",
        MediaQuality::P240 => "240p",
        MediaQuality::P360 => "360p",
        MediaQuality::P480 => "480p",
        MediaQuality::P720 => "720p",
        MediaQuality::P1080 => "1080p",
        MediaQuality::P1440 => "1440p",
        MediaQuality::P2160 => "2160p",
    }
}

const fn kind_token(kind: DownloadKind) -> &'static str {
    match kind {
        DownloadKind::VideoAndAudio => "video",
        DownloadKind::AudioOnly => "audio",
        DownloadKind::SubtitlesOnly => "subtitles",
    }
}
