//! Stats-for-Nerds telemetry snapshot and deterministic stream-selection helpers.

use ecclesia_tube_core::{
    AudioStream, AudioTrack, CaptionTrack, MediaQuality, PlayerEngineKind, StreamFormatMode,
    StreamManifest, VideoCodecPreference, VideoStream,
};
use serde::{Deserialize, Serialize};

/// Live diagnostic telemetry exposed to the Stats for Nerds overlay and CLI diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerTelemetry {
    /// Active playback engine kind.
    pub engine: PlayerEngineKind,
    /// Currently loaded video identifier, if any.
    pub video_id: Option<String>,
    /// Active video codec identifier (for example `av01`, `vp9`, `h264`).
    pub video_codec: Option<String>,
    /// Active audio codec identifier (for example `opus`, `aac`).
    pub audio_codec: Option<String>,
    /// Decoded video frame dimensions `(width, height)`.
    pub resolution: Option<(u32, u32)>,
    /// Container nominal frame rate.
    pub fps_container: Option<f64>,
    /// Estimated live rendered frame rate.
    pub fps_estimated: Option<f64>,
    /// Current video bitrate in bits per second.
    pub video_bitrate_bps: Option<u64>,
    /// Current audio bitrate in bits per second.
    pub audio_bitrate_bps: Option<u64>,
    /// Total dropped video frames since load.
    pub dropped_frames: u64,
    /// Active hardware decoder backend reported by the engine (for example `d3d11va`).
    pub hwdec_active: Option<String>,
    /// Audio output sample rate in Hz.
    pub audio_sample_rate_hz: Option<u32>,
    /// Audio output channel count.
    pub audio_channels: Option<u32>,
    /// Ahead demuxer/MSE buffer duration in seconds.
    pub cache_duration_secs: Option<f64>,
    /// Current playback speed multiplier (`0.07..=16.0`).
    pub playback_rate: f32,
    /// Current linear playback volume (`0.0..=10.0` when volume boost is active).
    pub volume: f32,
    /// Whether loudness normalization is active.
    pub loudness_norm_active: bool,
    /// Whether pitch preservation is active during speed changes.
    pub pitch_correction_active: bool,
    /// Available audio tracks for the loaded media.
    pub audio_tracks: Vec<AudioTrack>,
    /// Available subtitle/caption tracks for the loaded media.
    pub caption_tracks: Vec<CaptionTrack>,
}

impl Default for PlayerTelemetry {
    fn default() -> Self {
        Self {
            engine: PlayerEngineKind::Libmpv,
            video_id: None,
            video_codec: None,
            audio_codec: None,
            resolution: None,
            fps_container: None,
            fps_estimated: None,
            video_bitrate_bps: None,
            audio_bitrate_bps: None,
            dropped_frames: 0,
            hwdec_active: None,
            audio_sample_rate_hz: None,
            audio_channels: None,
            cache_duration_secs: None,
            playback_rate: 1.0,
            volume: 1.0,
            loudness_norm_active: false,
            pitch_correction_active: true,
            audio_tracks: Vec::new(),
            caption_tracks: Vec::new(),
        }
    }
}

/// Selected stream URLs and metadata extracted from a [`StreamManifest`] for a target quality.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedMediaStreams<'a> {
    /// Primary video (or muxed/HLS) URL passed to the player engine.
    pub primary_url: &'a str,
    /// Optional separate adaptive audio stream URL (when video is video-only).
    pub separate_audio_url: Option<&'a str>,
    /// True when `primary_url` is an HLS manifest.
    pub is_hls: bool,
    /// Selected video stream descriptor when chosen from `video_streams`.
    pub video: Option<&'a VideoStream>,
    /// Selected audio stream descriptor when chosen from `audio_streams`.
    pub audio: Option<&'a AudioStream>,
}

/// Maps a [`MediaQuality`] tier to its maximum vertical pixel height (`None` for [`MediaQuality::Auto`]).
#[must_use]
pub const fn target_max_height(quality: MediaQuality) -> Option<u32> {
    match quality {
        MediaQuality::Auto => None,
        MediaQuality::P144 => Some(144),
        MediaQuality::P240 => Some(240),
        MediaQuality::P360 => Some(360),
        MediaQuality::P480 => Some(480),
        MediaQuality::P720 => Some(720),
        MediaQuality::P1080 => Some(1080),
        MediaQuality::P1440 => Some(1440),
        MediaQuality::P2160 => Some(2160),
    }
}

/// Returns `true` when `mime_type` matches the requested [`VideoCodecPreference`].
#[must_use]
pub fn codec_matches_preference(mime_type: &str, preference: VideoCodecPreference) -> bool {
    match preference {
        VideoCodecPreference::Auto => true,
        VideoCodecPreference::Av1 => {
            let lower = mime_type.to_ascii_lowercase();
            lower.contains("av01") || lower.contains("av1")
        }
        VideoCodecPreference::Vp9 => {
            let lower = mime_type.to_ascii_lowercase();
            lower.contains("vp9") || lower.contains("vp09")
        }
        VideoCodecPreference::AvcH264 => {
            let lower = mime_type.to_ascii_lowercase();
            lower.contains("avc1")
                || lower.contains("h264")
                || (lower.contains("video/mp4")
                    && !lower.contains("av01")
                    && !lower.contains("av1")
                    && !lower.contains("vp9")
                    && !lower.contains("vp09")
                    && !lower.contains("hev1")
                    && !lower.contains("hvc1"))
        }
    }
}

pub(crate) fn fps_preference_rank(fps: u32, disable_high_framerate: bool) -> (bool, u32) {
    if disable_high_framerate {
        if fps <= 30 {
            (true, fps)
        } else {
            (false, u32::MAX.saturating_sub(fps))
        }
    } else {
        (true, fps)
    }
}

/// Under `VideoCodecPreference::Auto` at 1440p/4K (`height >= 1440`), prefers universally
/// hardware-accelerated 8-bit VP9 over heavier 10-bit HDR or software-decoded AV1 streams so
/// 4K playback starts rapidly and stays tightly A/V-synced across all GPUs.
fn auto_high_res_decode_rank(
    stream: &VideoStream,
    preferred_codec: VideoCodecPreference,
) -> (bool, u8) {
    if preferred_codec != VideoCodecPreference::Auto || stream.height < 1440 {
        return (true, 0);
    }
    let lower = stream.mime_type.to_ascii_lowercase();
    let codec_tier = if lower.contains("vp9") || lower.contains("vp09") {
        2
    } else if lower.contains("avc1") || lower.contains("h264") {
        1
    } else {
        0
    };
    (!stream.is_hdr, codec_tier)
}

/// Selects the best matching [`VideoStream`] honoring resolution `quality`, `preferred_codec`,
/// and `disable_high_framerate` (preferring `<= 30 fps` streams when enabled).
#[must_use]
pub fn select_best_video_stream(
    streams: &[VideoStream],
    quality: MediaQuality,
    preferred_codec: VideoCodecPreference,
    disable_high_framerate: bool,
) -> Option<&VideoStream> {
    if streams.is_empty() {
        return None;
    }
    let cap = target_max_height(quality).unwrap_or(1080);

    let best_under_cap = streams.iter().filter(|s| s.height <= cap).max_by_key(|s| {
        let (fps_ok, fps_score) = fps_preference_rank(s.fps, disable_high_framerate);
        let codec_ok = codec_matches_preference(&s.mime_type, preferred_codec);
        let (sdr_ok, auto_tier) = auto_high_res_decode_rank(s, preferred_codec);
        (
            fps_ok,
            codec_ok,
            s.height,
            sdr_ok,
            auto_tier,
            fps_score,
            s.bitrate_bps,
        )
    });

    if best_under_cap.is_some() {
        return best_under_cap;
    }

    // All available streams exceed the requested cap: pick the closest smallest stream,
    // breaking ties by framerate cap, preferred codec, hardware-friendly decode tier, and bitrate.
    streams.iter().min_by_key(|s| {
        let (fps_ok, _) = fps_preference_rank(s.fps, disable_high_framerate);
        let codec_ok = codec_matches_preference(&s.mime_type, preferred_codec);
        let (sdr_ok, auto_tier) = auto_high_res_decode_rank(s, preferred_codec);
        (
            s.height,
            !fps_ok,
            !codec_ok,
            !sdr_ok,
            std::cmp::Reverse(auto_tier),
            std::cmp::Reverse(s.bitrate_bps),
        )
    })
}

/// Selects the best matching [`VideoStream`] for `quality`, preferring the highest stream at or
/// below the requested resolution cap (or the lowest available stream if all exceed the cap).
#[must_use]
pub fn select_video_stream(streams: &[VideoStream], quality: MediaQuality) -> Option<&VideoStream> {
    select_best_video_stream(streams, quality, VideoCodecPreference::Auto, false)
}

/// Returns BCP-47 language match strength between `stream_lang` and `preferred`:
/// `2` for an exact case-insensitive match, `1` for a primary-subtag prefix match (for example
/// `"en"` matching `"en-US"`, `"en-GB"`, or `"en.4"`), and `0` for no match.
#[must_use]
pub fn bcp47_language_match_rank(stream_lang: &str, preferred: &str) -> u8 {
    let s = stream_lang.trim();
    let p = preferred.trim();
    if s.is_empty() || p.is_empty() {
        return 0;
    }
    if s.eq_ignore_ascii_case(p) {
        return 2;
    }
    let s_primary = s.split(['-', '_', '.']).next().unwrap_or(s);
    let p_primary = p.split(['-', '_', '.']).next().unwrap_or(p);
    if !s_primary.is_empty() && s_primary.eq_ignore_ascii_case(p_primary) {
        1
    } else {
        0
    }
}

pub(crate) fn audio_track_priority(stream: &AudioStream) -> u8 {
    let Some(name) = stream.track_name.as_deref() else {
        return 2;
    };
    let lower = name.to_ascii_lowercase();
    if lower.contains("original") {
        3
    } else if lower.contains("auto-dub")
        || lower.contains("auto dub")
        || lower.contains("dubbedauto")
        || lower.contains("descriptive")
    {
        0
    } else if lower.contains("dubbed") {
        1
    } else {
        2
    }
}

fn is_mp4_audio(stream: &AudioStream) -> bool {
    let lower = stream.mime_type.to_ascii_lowercase();
    lower.contains("audio/mp4") || lower.contains("mp4a")
}

/// Selects the best [`AudioStream`], honoring `preferred_lang` by exact or BCP-47 primary-subtag
/// match (for example `"en"` matching `"en-US"` or `"en.4"`). When `preferred_lang` is absent or
/// unmatched, stays within the creator's highest-priority primary language group rather than
/// switching to a higher-bitrate foreign auto-dub. When the extractor prioritized `audio/mp4`
/// (such as iOS streams where `audio/webm` can return HTTP 403), prefers `audio/mp4` within the
/// matched priority tier.
#[must_use]
pub fn select_audio_stream<'a>(
    streams: &'a [AudioStream],
    preferred_lang: Option<&str>,
) -> Option<&'a AudioStream> {
    if streams.is_empty() {
        return None;
    }
    let prefer_mp4 = streams.first().is_some_and(is_mp4_audio);

    if let Some(lang) = preferred_lang.map(str::trim).filter(|l| !l.is_empty()) {
        let lang_match = streams
            .iter()
            .filter_map(|a| {
                let rank = a
                    .language
                    .as_deref()
                    .map_or(0, |l| bcp47_language_match_rank(l, lang));
                (rank > 0).then_some((a, rank))
            })
            .max_by_key(|(a, rank)| {
                (
                    audio_track_priority(a),
                    *rank,
                    prefer_mp4 && is_mp4_audio(a),
                    a.bitrate_bps,
                )
            })
            .map(|(a, _)| a);
        if lang_match.is_some() {
            return lang_match;
        }
    }

    // Preserve the top-priority language group supplied first in `streams` (creator original /
    // default audio) so a slightly higher-bitrate foreign auto-dub is never chosen arbitrarily.
    let max_priority = streams.iter().map(audio_track_priority).max().unwrap_or(0);
    let primary_lang = streams
        .iter()
        .find(|a| audio_track_priority(a) == max_priority)
        .and_then(|a| a.language.as_deref())
        .map(str::trim)
        .filter(|l| !l.is_empty());

    if let Some(primary) = primary_lang {
        let primary_match = streams
            .iter()
            .filter_map(|a| {
                let rank = a
                    .language
                    .as_deref()
                    .map_or(0, |l| bcp47_language_match_rank(l, primary));
                (rank > 0).then_some((a, rank))
            })
            .max_by_key(|(a, rank)| {
                (
                    audio_track_priority(a),
                    *rank,
                    prefer_mp4 && is_mp4_audio(a),
                    a.bitrate_bps,
                )
            })
            .map(|(a, _)| a);
        if primary_match.is_some() {
            return primary_match;
        }
    }

    streams.iter().max_by_key(|a| {
        (
            audio_track_priority(a),
            prefer_mp4 && is_mp4_audio(a),
            a.bitrate_bps,
        )
    })
}

/// Resolves the optimal stream combination from `manifest` according to `quality` and `format_mode`.
#[must_use]
pub fn select_media_streams<'a>(
    manifest: &'a StreamManifest,
    quality: MediaQuality,
    format_mode: StreamFormatMode,
    preferred_audio_lang: Option<&str>,
) -> Option<SelectedMediaStreams<'a>> {
    select_media_streams_with_prefs(
        manifest,
        quality,
        format_mode,
        preferred_audio_lang,
        VideoCodecPreference::Auto,
        false,
    )
}

/// Resolves the optimal stream combination from `manifest` honoring `quality`, `format_mode`,
/// `preferred_audio_lang`, `preferred_codec`, and `disable_high_framerate`.
#[must_use]
pub fn select_media_streams_with_prefs<'a>(
    manifest: &'a StreamManifest,
    quality: MediaQuality,
    format_mode: StreamFormatMode,
    preferred_audio_lang: Option<&str>,
    preferred_codec: VideoCodecPreference,
    disable_high_framerate: bool,
) -> Option<SelectedMediaStreams<'a>> {
    match format_mode {
        StreamFormatMode::AudioOnly => {
            if let Some(audio) = select_audio_stream(&manifest.audio_streams, preferred_audio_lang)
            {
                return Some(SelectedMediaStreams {
                    primary_url: audio.url.as_str(),
                    separate_audio_url: None,
                    is_hls: false,
                    video: None,
                    audio: Some(audio),
                });
            }
            if let Some(hls) = manifest.hls_manifest_url.as_deref() {
                return Some(SelectedMediaStreams {
                    primary_url: hls,
                    separate_audio_url: None,
                    is_hls: true,
                    video: None,
                    audio: None,
                });
            }
            None
        }
        StreamFormatMode::Hls => {
            if let Some(hls) = manifest.hls_manifest_url.as_deref() {
                return Some(SelectedMediaStreams {
                    primary_url: hls,
                    separate_audio_url: None,
                    is_hls: true,
                    video: None,
                    audio: None,
                });
            }
            select_adaptive_or_progressive(
                manifest,
                quality,
                false,
                preferred_audio_lang,
                preferred_codec,
                disable_high_framerate,
            )
        }
        StreamFormatMode::Progressive => select_adaptive_or_progressive(
            manifest,
            quality,
            true,
            preferred_audio_lang,
            preferred_codec,
            disable_high_framerate,
        ),
        StreamFormatMode::AdaptiveDash => select_adaptive_or_progressive(
            manifest,
            quality,
            false,
            preferred_audio_lang,
            preferred_codec,
            disable_high_framerate,
        ),
    }
}

fn select_adaptive_or_progressive<'a>(
    manifest: &'a StreamManifest,
    quality: MediaQuality,
    prefer_muxed: bool,
    preferred_audio_lang: Option<&str>,
    preferred_codec: VideoCodecPreference,
    disable_high_framerate: bool,
) -> Option<SelectedMediaStreams<'a>> {
    if prefer_muxed {
        let muxed: Vec<&VideoStream> = manifest
            .video_streams
            .iter()
            .filter(|v| v.has_audio)
            .collect();
        if !muxed.is_empty() {
            let cap = target_max_height(quality).unwrap_or(1080);
            let chosen = muxed
                .iter()
                .copied()
                .filter(|v| v.height <= cap)
                .max_by_key(|v| {
                    let (fps_ok, fps_score) = fps_preference_rank(v.fps, disable_high_framerate);
                    let codec_ok = codec_matches_preference(&v.mime_type, preferred_codec);
                    (fps_ok, codec_ok, v.height, fps_score, v.bitrate_bps)
                })
                .or_else(|| {
                    muxed.iter().copied().min_by_key(|v| {
                        let (fps_ok, _) = fps_preference_rank(v.fps, disable_high_framerate);
                        let codec_ok = codec_matches_preference(&v.mime_type, preferred_codec);
                        (
                            v.height,
                            !fps_ok,
                            !codec_ok,
                            std::cmp::Reverse(v.bitrate_bps),
                        )
                    })
                });
            if let Some(video) = chosen {
                return Some(SelectedMediaStreams {
                    primary_url: video.url.as_str(),
                    separate_audio_url: None,
                    is_hls: false,
                    video: Some(video),
                    audio: None,
                });
            }
        }
    }

    if let Some(video) = select_best_video_stream(
        &manifest.video_streams,
        quality,
        preferred_codec,
        disable_high_framerate,
    ) {
        let audio = if video.has_audio {
            None
        } else {
            select_audio_stream(&manifest.audio_streams, preferred_audio_lang)
        };
        return Some(SelectedMediaStreams {
            primary_url: video.url.as_str(),
            separate_audio_url: audio.map(|a| a.url.as_str()),
            is_hls: false,
            video: Some(video),
            audio,
        });
    }

    if let Some(hls) = manifest.hls_manifest_url.as_deref() {
        return Some(SelectedMediaStreams {
            primary_url: hls,
            separate_audio_url: None,
            is_hls: true,
            video: None,
            audio: None,
        });
    }

    select_audio_stream(&manifest.audio_streams, preferred_audio_lang).map(|audio| {
        SelectedMediaStreams {
            primary_url: audio.url.as_str(),
            separate_audio_url: None,
            is_hls: false,
            video: None,
            audio: Some(audio),
        }
    })
}

#[cfg(test)]
mod tests {
    use ecclesia_tube_core::VideoId;

    use super::*;

    fn sample_manifest() -> StreamManifest {
        StreamManifest {
            video_id: VideoId::try_new("dQw4w9WgXcQ").expect("valid video id"),
            video_streams: vec![
                VideoStream {
                    url: "https://media.invalid/360p.mp4".to_owned(),
                    mime_type: "video/mp4".to_owned(),
                    height: 360,
                    fps: 30,
                    bitrate_bps: 700_000,
                    is_hdr: false,
                    has_audio: true,
                },
                VideoStream {
                    url: "https://media.invalid/1080p.webm".to_owned(),
                    mime_type: "video/webm; codecs=\"vp9\"".to_owned(),
                    height: 1080,
                    fps: 60,
                    bitrate_bps: 4_500_000,
                    is_hdr: false,
                    has_audio: false,
                },
                VideoStream {
                    url: "https://media.invalid/2160p.webm".to_owned(),
                    mime_type: "video/webm; codecs=\"av01.0.08M.08\"".to_owned(),
                    height: 2160,
                    fps: 60,
                    bitrate_bps: 16_000_000,
                    is_hdr: true,
                    has_audio: false,
                },
            ],
            audio_streams: vec![
                AudioStream {
                    url: "https://media.invalid/audio-en.webm".to_owned(),
                    mime_type: "audio/webm; codecs=\"opus\"".to_owned(),
                    bitrate_bps: 160_000,
                    language: Some("en".to_owned()),
                    track_name: Some("English (Original)".to_owned()),
                },
                AudioStream {
                    url: "https://media.invalid/audio-ar.webm".to_owned(),
                    mime_type: "audio/webm; codecs=\"opus\"".to_owned(),
                    bitrate_bps: 128_000,
                    language: Some("ar".to_owned()),
                    track_name: Some("Arabic".to_owned()),
                },
            ],
            hls_manifest_url: Some("https://media.invalid/live.m3u8".to_owned()),
            captions: Vec::new(),
            storyboard: None,
            expires_at_unix: None,
            stream_user_agent: None,
        }
    }

    #[test]
    fn selects_adaptive_video_and_matching_language_audio() {
        let manifest = sample_manifest();
        let chosen = select_media_streams(
            &manifest,
            MediaQuality::P1080,
            StreamFormatMode::AdaptiveDash,
            Some("ar"),
        )
        .expect("select streams");
        assert_eq!(chosen.primary_url, "https://media.invalid/1080p.webm");
        assert_eq!(
            chosen.separate_audio_url,
            Some("https://media.invalid/audio-ar.webm")
        );
        assert!(!chosen.is_hls);
    }

    #[test]
    fn selects_progressive_muxed_and_audio_only_modes() {
        let manifest = sample_manifest();
        let prog = select_media_streams(
            &manifest,
            MediaQuality::P1080,
            StreamFormatMode::Progressive,
            None,
        )
        .expect("select progressive");
        assert_eq!(prog.primary_url, "https://media.invalid/360p.mp4");
        assert!(prog.separate_audio_url.is_none());

        let audio = select_media_streams(
            &manifest,
            MediaQuality::P1080,
            StreamFormatMode::AudioOnly,
            None,
        )
        .expect("select audio only");
        assert_eq!(audio.primary_url, "https://media.invalid/audio-en.webm");
        assert!(audio.video.is_none());
    }

    #[test]
    fn honors_codec_preference_and_disable_high_framerate() {
        let streams = vec![
            VideoStream {
                url: "https://media.invalid/1080p60-vp9.webm".to_owned(),
                mime_type: "video/webm; codecs=\"vp09.00.41.08\"".to_owned(),
                height: 1080,
                fps: 60,
                bitrate_bps: 4_800_000,
                is_hdr: false,
                has_audio: false,
            },
            VideoStream {
                url: "https://media.invalid/1080p30-av1.mp4".to_owned(),
                mime_type: "video/mp4; codecs=\"av01.0.08M.08\"".to_owned(),
                height: 1080,
                fps: 30,
                bitrate_bps: 3_200_000,
                is_hdr: false,
                has_audio: false,
            },
            VideoStream {
                url: "https://media.invalid/1080p30-h264.mp4".to_owned(),
                mime_type: "video/mp4; codecs=\"avc1.640028\"".to_owned(),
                height: 1080,
                fps: 30,
                bitrate_bps: 4_100_000,
                is_hdr: false,
                has_audio: false,
            },
            VideoStream {
                url: "https://media.invalid/1080p30-vp9.webm".to_owned(),
                mime_type: "video/webm; codecs=\"vp9\"".to_owned(),
                height: 1080,
                fps: 30,
                bitrate_bps: 3_600_000,
                is_hdr: false,
                has_audio: false,
            },
        ];

        // AV1 inside MP4 container must match Av1 and must NOT match AvcH264.
        assert!(codec_matches_preference(
            &streams[1].mime_type,
            VideoCodecPreference::Av1
        ));
        assert!(!codec_matches_preference(
            &streams[1].mime_type,
            VideoCodecPreference::AvcH264
        ));

        let av1 = select_best_video_stream(
            &streams,
            MediaQuality::P1080,
            VideoCodecPreference::Av1,
            false,
        )
        .expect("select av1");
        assert_eq!(av1.url, "https://media.invalid/1080p30-av1.mp4");

        let h264 = select_best_video_stream(
            &streams,
            MediaQuality::P1080,
            VideoCodecPreference::AvcH264,
            false,
        )
        .expect("select h264");
        assert_eq!(h264.url, "https://media.invalid/1080p30-h264.mp4");

        let vp9_60 = select_best_video_stream(
            &streams,
            MediaQuality::P1080,
            VideoCodecPreference::Vp9,
            false,
        )
        .expect("select vp9 60fps");
        assert_eq!(vp9_60.url, "https://media.invalid/1080p60-vp9.webm");

        let vp9_30 = select_best_video_stream(
            &streams,
            MediaQuality::P1080,
            VideoCodecPreference::Vp9,
            true,
        )
        .expect("select vp9 30fps");
        assert_eq!(vp9_30.url, "https://media.invalid/1080p30-vp9.webm");
        assert!(vp9_30.fps <= 30);

        let auto_no_hfr = select_best_video_stream(
            &streams,
            MediaQuality::P1080,
            VideoCodecPreference::Auto,
            true,
        )
        .expect("select auto <= 30fps");
        assert!(auto_no_hfr.fps <= 30);
    }

    #[test]
    fn audio_selection_matches_bcp47_prefix_and_avoids_foreign_auto_dubs() {
        assert_eq!(bcp47_language_match_rank("en-US", "en"), 1);
        assert_eq!(bcp47_language_match_rank("en.4", "en"), 1);
        assert_eq!(bcp47_language_match_rank("en", "en"), 2);
        assert_eq!(bcp47_language_match_rank("it", "en"), 0);

        let streams = vec![
            AudioStream {
                url: "https://media.invalid/en-us-orig.m4a".to_owned(),
                mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".to_owned(),
                bitrate_bps: 132_000,
                language: Some("en-US".to_owned()),
                track_name: Some("English (Original)".to_owned()),
            },
            AudioStream {
                url: "https://media.invalid/it-autodub.m4a".to_owned(),
                mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".to_owned(),
                bitrate_bps: 136_000,
                language: Some("it".to_owned()),
                track_name: Some("Italian (auto-dubbed)".to_owned()),
            },
            AudioStream {
                url: "https://media.invalid/fr-dub.m4a".to_owned(),
                mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".to_owned(),
                bitrate_bps: 140_000,
                language: Some("fr".to_owned()),
                track_name: Some("French".to_owned()),
            },
        ];

        // "en" matches "en-US" via BCP-47 primary subtag prefix instead of jumping to higher-bitrate Italian.
        let en = select_audio_stream(&streams, Some("en")).expect("select en-US");
        assert_eq!(en.url, "https://media.invalid/en-us-orig.m4a");

        // No preferred language stays in the creator's primary Original language group.
        let default_pick = select_audio_stream(&streams, None).expect("select original");
        assert_eq!(default_pick.url, "https://media.invalid/en-us-orig.m4a");

        // Explicit foreign preference still works when requested.
        let fr = select_audio_stream(&streams, Some("fr-CA")).expect("select fr");
        assert_eq!(fr.url, "https://media.invalid/fr-dub.m4a");
    }

    #[test]
    fn auto_4k_prefers_hw_friendly_sdr_vp9_while_explicit_av1_honors_av1() {
        let streams = vec![
            VideoStream {
                url: "https://media.invalid/2160p60-av1-hdr.mp4".to_owned(),
                mime_type: "video/mp4; codecs=\"av01.0.12M.10\"".to_owned(),
                height: 2160,
                fps: 60,
                bitrate_bps: 32_000_000,
                is_hdr: true,
                has_audio: false,
            },
            VideoStream {
                url: "https://media.invalid/2160p60-vp9-sdr.webm".to_owned(),
                mime_type: "video/webm; codecs=\"vp09.00.51.08\"".to_owned(),
                height: 2160,
                fps: 60,
                bitrate_bps: 24_000_000,
                is_hdr: false,
                has_audio: false,
            },
        ];

        let auto_pick = select_best_video_stream(
            &streams,
            MediaQuality::P2160,
            VideoCodecPreference::Auto,
            false,
        )
        .expect("auto 4k pick");
        assert_eq!(auto_pick.url, "https://media.invalid/2160p60-vp9-sdr.webm");

        let explicit_av1 = select_best_video_stream(
            &streams,
            MediaQuality::P2160,
            VideoCodecPreference::Av1,
            false,
        )
        .expect("explicit av1 4k pick");
        assert_eq!(
            explicit_av1.url,
            "https://media.invalid/2160p60-av1-hdr.mp4"
        );
    }
}
