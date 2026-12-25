//! Decoupled extraction router combining pure-Rust `rustypipe`, conditional ETag /
//! `If-Modified-Since` RSS, optional signed sidecar fallback (`yt-dlp` + `bgutil-pot`),
//! optional self-hosted privacy proxy instances, and native SOCKS5h/HTTP(S) proxy routing.

mod cache;
pub mod innertube_extra;
pub mod innertube_player;
pub mod multi_platform;
pub mod piped_client;
pub mod proxy;
pub mod proxy_instance;
pub mod router;
pub mod rss;
pub mod rustypipe_client;
pub mod sidecar;

use ecclesia_tube_core::MediaError;
use thiserror::Error;

pub use innertube_extra::{
    ChannelAboutDetails, ChannelExtendedTab, ChannelExternalLink, ChannelHomeData,
    ChannelPlaylistsPage, ChannelPostsPage, ChannelVideosPage, ExploreCategory, LiveChatMode,
    LiveChatPage, RemotePlaylistPage, extract_browse_continuation_token,
    extract_browse_endpoint_from_resolve_url, extract_live_chat_continuation,
    find_channel_tab_params, interleave_explore_videos, normalize_hashtag,
    parse_innertube_channel_home_json, parse_innertube_channel_videos_page_json,
    parse_innertube_community_posts_json, parse_innertube_heatmap_json,
    parse_innertube_live_chat_json, parse_innertube_playlists_json,
    parse_innertube_playlists_page_json, parse_innertube_posts_page_json,
    parse_innertube_remote_playlist_page_json, parse_innertube_video_grid_json,
    parse_relative_time_unix,
};
pub use innertube_player::{
    DEFAULT_INNERTUBE_BASE_URL, DirectClientKind, DirectInnerTubePlayer, DirectPlayerMetadata,
    DirectPlayerResolution, IOS_PRODUCER_USER_AGENT, ParsedInnerTubePlayer, RangeVerificationMode,
    StreamProbeTarget, VISIONOS_USER_AGENT, compute_mid_stream_probe_offset,
    details_from_direct_metadata, merge_direct_metadata_into_details, parse_innertube_player_json,
    parse_storyboard_spec,
};
pub use multi_platform::{
    UniversalMediaResult, build_direct_stream_result, extract_universal_media,
    extract_youtube_video_id, parse_dailymotion_metadata_json,
    parse_internet_archive_metadata_json, parse_odysee_page, parse_peertube_video_json,
    parse_podcast_feed_xml, parse_vimeo_config_json,
};
pub use piped_client::{
    PipedInstanceClient, parse_piped_channel_json, parse_piped_comments_json,
    parse_piped_playlist_json, parse_piped_search_json, parse_piped_streams_json,
};
pub use proxy::{
    DEFAULT_HTTP_TIMEOUT, DEFAULT_USER_AGENT, ProxyCredentials, ProxyProbeResult,
    build_streaming_ureq_agent, build_ureq_agent, build_ureq_proxy, format_proxy_uri,
    probe_agent_connectivity, validate_proxy_settings,
};
pub use proxy_instance::{
    InstanceHealth, ProxyInstanceClient, build_proxy_search_path, parse_proxy_video_json,
};
pub use router::{ExtractionRouter, ExtractionSourceKind, ExtractorConfig, PrimaryBackendMode};
pub use rss::{
    ConditionalRssResult, DEFAULT_RSS_BASE_URL, RssBatchConfig, RssBatchProgress, RssBatchReport,
    RssChannelRefreshStatus, RssChannelTarget, RssFetchOutcome, RssValidatorUpdate,
    build_rss_feed_url, fetch_channel_rss_xml, fetch_rss_conditional, parse_atom_feed,
    parse_rfc3339_unix, refresh_subscriptions_batched,
};
pub use rustypipe_client::{
    RustyPipeClient, RustyPipeClientConfig, audio_track_priority, build_rustypipe_client,
    build_rustypipe_search_filter, default_rustypipe_cache_dir, default_stream_user_agent,
    extract_comment_continuation_token, has_playable_streams, infer_fps_from_label,
    is_default_search_filters, map_rustypipe_error, map_video_details, map_video_player,
    map_video_player_with_user_agent, normalize_thumbnail_url, normalize_video_mime_with_codec,
    parse_innertube_comments_json, prioritize_client_order,
};
pub use sidecar::{
    SidecarExtractor, SidecarToolchain, parse_ytdlp_playlist_json, parse_ytdlp_video_json,
};

/// Extraction-layer error wrapping transport, XML, and upstream failures.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ExtractError {
    /// Canonical media error.
    #[error(transparent)]
    Media(#[from] MediaError),
    /// XML parsing error while reading an Atom/RSS feed.
    #[error("rss xml parse error: {0}")]
    Xml(#[from] quick_xml::Error),
    /// Upstream `rustypipe` client construction or request failure.
    #[error("rustypipe error: {0}")]
    RustyPipe(String),
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    use ecclesia_tube_core::{
        ChannelId, FeedKind, MediaSource, PlaylistId, ProxyProtocol, ProxySettings,
        SearchDateFilter, SearchDurationFilter, SearchFeatureFilter, SearchFilters,
        SearchResultItem, SearchSortOrder, SearchTypeFilter, VideoId,
    };

    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ExtractionRouter>();
        assert_send_sync::<RustyPipeClient>();
        assert_send_sync::<DirectInnerTubePlayer>();
        assert_send_sync::<SidecarExtractor>();
        assert_send_sync::<ProxyInstanceClient>();
        assert_send_sync::<PipedInstanceClient>();
        assert_send_sync::<LiveChatPage>();
        assert_send_sync::<ChannelAboutDetails>();
    };

    #[test]
    fn parses_full_atom_feed_with_entities_dates_thumbs_and_views() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns:yt="http://www.youtube.com/xml/schemas/2015"
              xmlns:media="http://search.yahoo.com/mrss/">
            <author><name>Systems &amp; Audio</name></author>
            <entry>
                <yt:videoId>abc123XYZ00</yt:videoId>
                <title>Rust &amp; DirectComposition &#39;Deep Dive&#39;</title>
                <published>2026-12-20T15:30:00+00:00</published>
                <author><name>Systems &amp; Audio</name></author>
                <media:group>
                    <media:thumbnail url="https://img.example/hq.jpg" width="480" height="360"/>
                    <media:community>
                        <media:statistics views="42100"/>
                    </media:community>
                </media:group>
            </entry>
        </feed>"#;

        let channel = ChannelId::try_new("UC1234567890").expect("valid channel id");
        let items =
            parse_atom_feed(&channel, "Fallback Name", FeedKind::Videos, xml).expect("parse feed");
        assert_eq!(items.len(), 1);
        let video = &items[0].video;
        assert_eq!(video.id.as_str(), "abc123XYZ00");
        assert_eq!(video.title, "Rust & DirectComposition 'Deep Dive'");
        assert_eq!(video.channel_name, "Systems & Audio");
        assert_eq!(video.view_count, Some(42_100));
        assert_eq!(
            video.thumbnail_url.as_deref(),
            Some("https://img.example/hq.jpg")
        );
        assert_eq!(
            video.published_unix,
            parse_rfc3339_unix("2026-12-20T15:30:00Z")
        );
        assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
    }

    #[test]
    fn rss_batch_refresh_handles_304_fast_path_updates_and_progress_callbacks() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let lower = req.to_ascii_lowercase();

                if lower.contains("if-none-match: \"etag-v1\"") {
                    let resp = "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n";
                    stream.write_all(resp.as_bytes()).expect("write 304");
                } else {
                    let xml = r#"<feed xmlns:yt="http://www.youtube.com/xml/schemas/2015">
                        <entry>
                            <yt:videoId>freshVid001</yt:videoId>
                            <title>Fresh Episode</title>
                            <published>2026-12-22T10:00:00Z</published>
                        </entry>
                    </feed>"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"etag-v2\"\r\nLast-Modified: Tue, 22 Dec 2026 10:00:00 GMT\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
                        xml.len()
                    );
                    stream.write_all(resp.as_bytes()).expect("write 200");
                }
                let _ = stream.flush();
            }
        });

        let targets = vec![
            RssChannelTarget {
                channel_id: ChannelId::try_new("UC_UNCHANGED").expect("ch1"),
                channel_name: "Unchanged".to_owned(),
                feed_kind: FeedKind::Videos,
                etag: Some("\"etag-v1\"".to_owned()),
                last_modified: None,
            },
            RssChannelTarget {
                channel_id: ChannelId::try_new("UC_UPDATED").expect("ch2"),
                channel_name: "Updated".to_owned(),
                feed_kind: FeedKind::Videos,
                etag: None,
                last_modified: None,
            },
        ];

        let cfg = RssBatchConfig {
            base_url: format!("http://{addr}/feeds/videos.xml"),
            batch_size: 4,
            concurrency: 2,
            max_retries: 0,
            base_backoff: Duration::from_millis(1),
            batch_pause: Duration::ZERO,
        };

        let mut progress_steps = Vec::new();
        let agent = ureq::Agent::new_with_defaults();
        let report = refresh_subscriptions_batched(
            &agent,
            &targets,
            &cfg,
            Some(&mut |p| progress_steps.push(p)),
        );

        server.join().expect("server");
        assert_eq!(progress_steps.len(), 2);
        assert_eq!(report.not_modified_count, 1);
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0].video.id.as_str(), "freshVid001");
        assert_eq!(report.validators.len(), 1);
        assert_eq!(report.validators[0].etag.as_deref(), Some("\"etag-v2\""));
        assert!(report.failures.is_empty());
    }

    #[test]
    fn sidecar_parses_real_ytdlp_single_json_fixture_and_builds_safe_args() {
        let fixture = r#"{
            "id": "dQw4w9WgXcQ",
            "title": "Architecture Talk",
            "description": "Full talk description",
            "channel_id": "UC9999999999",
            "channel": "Systems Lab",
            "channel_is_verified": true,
            "duration": 612.4,
            "view_count": 98765,
            "like_count": 4321,
            "timestamp": 1766100000,
            "thumbnail": "https://img.example/maxres.jpg",
            "is_live": false,
            "formats": [
                {
                    "url": "https://cdn.example/video-1080.webm",
                    "ext": "webm",
                    "vcodec": "vp09.00.41.08",
                    "acodec": "none",
                    "height": 1080,
                    "fps": 60.0,
                    "vbr": 3200.5,
                    "dynamic_range": "HDR10"
                },
                {
                    "url": "https://cdn.example/audio-opus.webm",
                    "ext": "webm",
                    "vcodec": "none",
                    "acodec": "opus",
                    "abr": 160.0,
                    "language": "en",
                    "format_note": "English original"
                },
                {
                    "url": "https://cdn.example/prog-360.mp4",
                    "ext": "mp4",
                    "vcodec": "avc1.42001E",
                    "acodec": "mp4a.40.2",
                    "height": 360,
                    "fps": 30.0,
                    "tbr": 650.0
                },
                {
                    "ext": "mhtml",
                    "width": 160,
                    "height": 90,
                    "rows": 5,
                    "columns": 5,
                    "fragments": [{ "url": "https://img.example/sb0.jpg", "duration": 50.0 }]
                }
            ],
            "chapters": [
                { "title": "Opening", "start_time": 0.0 },
                { "title": "Zero-Airspace Video", "start_time": 120.0 }
            ],
            "subtitles": {
                "en": [{ "url": "https://sub.example/en.vtt", "ext": "vtt", "name": "English" }]
            },
            "automatic_captions": {
                "ar": [{ "url": "https://sub.example/ar.vtt", "ext": "vtt", "name": "Arabic" }]
            }
        }"#;

        let vid = VideoId::try_new("dQw4w9WgXcQ").expect("vid");
        let (details, manifest) = parse_ytdlp_video_json(fixture, &vid).expect("parse ytdlp json");
        assert_eq!(details.summary.title, "Architecture Talk");
        assert_eq!(details.summary.duration_secs, Some(612));
        assert!(details.channel_verified);
        assert_eq!(details.chapters.len(), 2);
        assert_eq!(details.chapters[1].start_secs, 120);

        assert_eq!(manifest.video_streams.len(), 2);
        assert_eq!(manifest.video_streams[0].height, 1080);
        assert!(manifest.video_streams[0].is_hdr);
        assert!(!manifest.video_streams[0].has_audio);
        assert!(manifest.video_streams[1].has_audio);
        assert_eq!(manifest.audio_streams.len(), 1);
        assert_eq!(manifest.audio_streams[0].language.as_deref(), Some("en"));
        assert_eq!(manifest.captions.len(), 2);
        assert!(manifest.storyboard.is_some());

        let extractor = SidecarExtractor::new(
            SidecarToolchain {
                yt_dlp_path: Some(std::path::PathBuf::from("yt-dlp")),
                bgutil_pot_path: Some(std::path::PathBuf::from("bgutil-pot")),
                js_runtime: Some("deno".to_owned()),
            },
            Some("socks5h://127.0.0.1:9050".to_owned()),
        );
        let args = extractor.build_video_json_args(&vid);
        assert!(args.contains(&"--dump-single-json".to_owned()));
        assert!(args.contains(&"--no-warnings".to_owned()));
        assert!(args.contains(&"--no-playlist".to_owned()));
        assert!(args.contains(&"--proxy".to_owned()));
        assert!(args.contains(&"--".to_owned()));
    }

    #[test]
    fn proxy_instance_pool_ranks_instances_and_fails_over_on_500() {
        // Server 1 always returns 500 to force failover.
        let failing_listener = TcpListener::bind("127.0.0.1:0").expect("bind failing");
        let failing_addr = failing_listener.local_addr().expect("failing addr");
        let failing_hits = Arc::new(AtomicUsize::new(0));
        let failing_hits_srv = Arc::clone(&failing_hits);
        let failing_srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = failing_listener.accept().expect("accept failing");
                failing_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });

        // Server 2 returns valid REST API v1 responses for stats, video, search, comments, playlist.
        let healthy_listener = TcpListener::bind("127.0.0.1:0").expect("bind healthy");
        let healthy_addr = healthy_listener.local_addr().expect("healthy addr");
        let healthy_srv = thread::spawn(move || {
            for _ in 0..5 {
                let (mut s, _) = healthy_listener.accept().expect("accept healthy");
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();

                let body = if line.contains("/api/v1/stats") {
                    r#"{"software":{"version":"2.2026"}}"#.to_owned()
                } else if line.contains("/api/v1/videos/") {
                    serde_json::json!({
                        "videoId": "vid12345678",
                        "title": "Proxy Video",
                        "description": "Served via self-hosted instance",
                        "author": "Proxy Channel",
                        "authorId": "UC_PROXY_1",
                        "authorVerified": true,
                        "lengthSeconds": 180,
                        "viewCount": 500,
                        "likeCount": 42,
                        "formatStreams": [
                            { "url": "https://proxy.example/720.mp4", "type": "video/mp4", "resolution": "720p", "fps": 30 }
                        ],
                        "adaptiveFormats": [
                            { "url": "https://proxy.example/audio.webm", "type": "audio/webm", "bitrate": "128000", "audioQuality": "AUDIO_QUALITY_MEDIUM" }
                        ],
                        "captions": [
                            { "label": "English", "language_code": "en", "url": "https://proxy.example/en.vtt" }
                        ]
                    })
                    .to_string()
                } else if line.contains("/api/v1/search") {
                    serde_json::json!([
                        { "type": "video", "videoId": "sVid0000001", "title": "Search Result", "author": "Chan", "authorId": "UC_S1", "lengthSeconds": 95 }
                    ])
                    .to_string()
                } else if line.contains("/api/v1/playlists/") {
                    serde_json::json!({
                        "playlistId": "PL_TEST_1",
                        "title": "Curated Series",
                        "description": "Series desc",
                        "videoCount": 1,
                        "videos": [
                            { "videoId": "pVid0000001", "title": "Part 1", "author": "Chan", "authorId": "UC_P1", "lengthSeconds": 300 }
                        ]
                    })
                    .to_string()
                } else {
                    serde_json::json!({
                        "comments": [
                            { "commentId": "c1", "author": "Viewer", "content": "Great talk!", "publishedText": "1 day ago", "likeCount": 7, "isPinned": true, "replies": { "replyCount": 2 } }
                        ],
                        "continuation": "next-page-token"
                    })
                    .to_string()
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(resp.as_bytes()).expect("write ok");
            }
        });

        let cfg = ExtractorConfig {
            primary_mode: PrimaryBackendMode::ProxyAndSidecarOnly,
            allow_sidecar_fallback: false,
            proxy_instance_url: Some(format!("http://{failing_addr}")),
            proxy_instance_fallbacks: vec![format!("http://{healthy_addr}")],
            ..ExtractorConfig::default()
        };
        let router = ExtractionRouter::new(cfg, None).expect("router");

        // Initial call hits failing instance first, then fails over transparently to healthy instance.
        let vid = VideoId::try_new("vid12345678").expect("vid");
        let manifest = router
            .resolve_streams(&vid)
            .expect("failover resolve streams");
        assert_eq!(failing_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            router.last_source(),
            Some(ExtractionSourceKind::SelfHostedProxy)
        );
        assert_eq!(manifest.video_streams.len(), 1);
        assert_eq!(manifest.audio_streams.len(), 1);
        assert_eq!(manifest.captions.len(), 1);

        // Health probe ranks healthy instance first.
        let health = router.probe_proxy_instances();
        assert_eq!(health.len(), 2);
        assert!(health[0].healthy);
        assert!(!health[1].healthy);

        // Subsequent search, playlist, and comments go straight to the ranked healthy instance.
        let filters = SearchFilters {
            kind: SearchTypeFilter::Video,
            duration: SearchDurationFilter::Short,
            date: SearchDateFilter::ThisWeek,
            sort: SearchSortOrder::UploadDate,
            features: vec![SearchFeatureFilter::Hd, SearchFeatureFilter::Subtitles],
            family_safe_only: true,
        };
        let search_res = router.search("rust", &filters, None).expect("search");
        assert_eq!(search_res.items.len(), 1);
        assert!(matches!(search_res.items[0], SearchResultItem::Video(_)));

        let pl_id = PlaylistId::try_new("PL_TEST_1").expect("pl");
        let (pl_sum, pl_entries) = router.fetch_playlist(&pl_id).expect("playlist");
        assert_eq!(pl_sum.title, "Curated Series");
        assert_eq!(pl_entries.len(), 1);

        let (comments, next_tok) = router.fetch_comments(&vid, None).expect("comments");
        assert_eq!(comments.len(), 1);
        assert!(comments[0].is_pinned);
        assert_eq!(comments[0].reply_count, 2);
        assert_eq!(next_tok.as_deref(), Some("next-page-token"));

        failing_srv.join().expect("failing server");
        healthy_srv.join().expect("healthy server");
    }

    #[test]
    fn socks5h_proxy_configuration_wires_remote_dns_into_ureq_agent() {
        let mut settings = ProxySettings {
            enabled: true,
            protocol: ProxyProtocol::Socks5h,
            host: "127.0.0.1".to_owned(),
            port: 9050,
            username: Some("toruser".to_owned()),
            ..ProxySettings::default()
        };

        let creds = ProxyCredentials::new(Some("secret".to_owned()));
        let uri = format_proxy_uri(&settings, Some(&creds)).expect("proxy uri");
        assert_eq!(uri, "socks5h://toruser:secret@127.0.0.1:9050");

        let proxy = build_ureq_proxy(&settings, Some(&creds))
            .expect("build proxy")
            .expect("some proxy");
        assert_eq!(proxy.protocol(), ureq::ProxyProtocol::Socks5h);
        assert!(!proxy.resolve_target());

        let _agent = build_ureq_agent(Some(&settings), Some(&creds), Duration::from_secs(5))
            .expect("build ureq agent with socks5h");

        // Invalid port 0 is rejected cleanly.
        settings.port = 0;
        assert!(validate_proxy_settings(&settings).is_err());
    }

    #[test]
    fn search_filter_builders_cover_all_filter_dimensions() {
        let filters = SearchFilters {
            kind: SearchTypeFilter::Video,
            duration: SearchDurationFilter::Long,
            date: SearchDateFilter::ThisMonth,
            sort: SearchSortOrder::ViewCount,
            features: vec![
                SearchFeatureFilter::FourK,
                SearchFeatureFilter::Hdr,
                SearchFeatureFilter::CreativeCommons,
            ],
            family_safe_only: false,
        };
        let _rp = build_rustypipe_search_filter(&filters);
        let path = build_proxy_search_path("hello world", &filters, 2);
        assert!(path.contains("q=hello+world"));
        assert!(path.contains("page=2"));
        assert!(path.contains("duration=long"));
        assert!(path.contains("date=month"));
        assert!(path.contains("sort=views"));
        assert!(path.contains("features=4k,hdr,creative_commons"));
    }

    #[test]
    fn thumbnail_normalization_default_filters_and_stream_presence_checks_work() {
        assert_eq!(
            normalize_thumbnail_url("//yt3.ggpht.com/avatar.jpg"),
            "https://yt3.ggpht.com/avatar.jpg"
        );
        assert_eq!(
            normalize_thumbnail_url("https://i.ytimg.com/vi/abc/hqdefault.jpg"),
            "https://i.ytimg.com/vi/abc/hqdefault.jpg"
        );

        let default_filters = SearchFilters::default();
        assert!(is_default_search_filters(&default_filters));

        let non_default = SearchFilters {
            sort: SearchSortOrder::UploadDate,
            ..SearchFilters::default()
        };
        assert!(!is_default_search_filters(&non_default));

        let vid = VideoId::try_new("dQw4w9WgXcQ").expect("vid");
        let empty = ecclesia_tube_core::StreamManifest {
            video_id: vid.clone(),
            video_streams: Vec::new(),
            audio_streams: Vec::new(),
            hls_manifest_url: None,
            captions: Vec::new(),
            storyboard: None,
            expires_at_unix: None,
            stream_user_agent: None,
        };
        assert!(!has_playable_streams(&empty));

        let with_hls = ecclesia_tube_core::StreamManifest {
            hls_manifest_url: Some("https://cdn.example/live.m3u8".to_owned()),
            ..empty
        };
        assert!(has_playable_streams(&with_hls));
    }

    #[test]
    fn video_stream_codec_mime_and_fps_are_normalized_across_extractors() {
        use rustypipe::model::{VideoCodec, VideoFormat};

        assert_eq!(
            normalize_video_mime_with_codec("video/mp4", VideoFormat::Mp4, VideoCodec::Av01),
            "video/mp4; codecs=\"av01\""
        );
        assert_eq!(
            normalize_video_mime_with_codec("video/webm", VideoFormat::Webm, VideoCodec::Vp9),
            "video/webm; codecs=\"vp9\""
        );
        assert_eq!(
            normalize_video_mime_with_codec("", VideoFormat::Mp4, VideoCodec::Avc1),
            "video/mp4; codecs=\"avc1\""
        );
        assert_eq!(
            normalize_video_mime_with_codec(
                "video/webm; codecs=\"vp09.00.41.08\"",
                VideoFormat::Webm,
                VideoCodec::Vp9,
            ),
            "video/webm; codecs=\"vp09.00.41.08\""
        );
        assert_eq!(infer_fps_from_label(60, "1080p60"), 60);
        assert_eq!(infer_fps_from_label(24, "1080p"), 24);
        assert_eq!(infer_fps_from_label(0, "premium 1080p60 HDR"), 60);
        assert_eq!(infer_fps_from_label(0, "720p"), 30);

        // Verify yt-dlp fixture carries accurate AV1/VP9/AVC1 codec MIME + 30fps/60fps distinction.
        let ytdlp_json = r#"{
            "id": "codecTest01",
            "title": "Codec Matrix",
            "channel_id": "UC1234567890",
            "channel": "Codec Lab",
            "formats": [
                {
                    "url": "https://cdn.example/av1-1080-60.mp4",
                    "ext": "mp4",
                    "vcodec": "av01.0.08M.08",
                    "acodec": "none",
                    "height": 1080,
                    "fps": 60.0,
                    "vbr": 2200.0
                },
                {
                    "url": "https://cdn.example/vp9-1080-30.webm",
                    "ext": "webm",
                    "vcodec": "vp9",
                    "acodec": "none",
                    "height": 1080,
                    "fps": 29.97,
                    "vbr": 2500.0
                },
                {
                    "url": "https://cdn.example/h264-720-30.mp4",
                    "ext": "mp4",
                    "vcodec": "h264",
                    "acodec": "mp4a.40.2",
                    "height": 720,
                    "format_note": "720p",
                    "tbr": 1400.0
                }
            ]
        }"#;
        let vid = VideoId::try_new("codecTest01").expect("vid");
        let (_, manifest) = parse_ytdlp_video_json(ytdlp_json, &vid).expect("parse ytdlp");
        assert_eq!(manifest.video_streams.len(), 3);
        assert_eq!(manifest.video_streams[0].fps, 60);
        assert!(manifest.video_streams[0].mime_type.contains("av01"));
        assert_eq!(manifest.video_streams[1].fps, 30);
        assert!(manifest.video_streams[1].mime_type.contains("vp9"));
        assert_eq!(manifest.video_streams[2].fps, 30);
        assert!(manifest.video_streams[2].mime_type.contains("avc1"));
        assert!(manifest.video_streams[2].has_audio);

        // Verify self-hosted proxy instance parser handles float/string fps + encoding fallback.
        let proxy_json = r#"{
            "videoId": "codecTest01",
            "title": "Proxy Codecs",
            "author": "Proxy Lab",
            "authorId": "UC1234567890",
            "adaptiveFormats": [
                {
                    "url": "https://proxy.example/1080-av1.mp4",
                    "type": "video/mp4",
                    "encoding": "av1",
                    "qualityLabel": "1080p60 HDR",
                    "fps": "59.94",
                    "bitrate": 3000000
                },
                {
                    "url": "https://proxy.example/1080-vp9.webm",
                    "type": "video/webm",
                    "encoding": "vp9",
                    "resolution": "1080p",
                    "fps": 30,
                    "bitrate": 2800000
                }
            ]
        }"#;
        let (_, proxy_manifest) = parse_proxy_video_json(proxy_json, &vid).expect("parse proxy");
        assert_eq!(proxy_manifest.video_streams.len(), 2);
        assert_eq!(proxy_manifest.video_streams[0].fps, 60);
        assert!(proxy_manifest.video_streams[0].is_hdr);
        assert!(proxy_manifest.video_streams[0].mime_type.contains("av01"));
        assert_eq!(proxy_manifest.video_streams[1].fps, 30);
        assert!(proxy_manifest.video_streams[1].mime_type.contains("vp9"));
    }

    #[test]
    fn audio_track_sorting_prioritizes_original_and_default_over_higher_bitrate_auto_dubs() {
        let player_json = serde_json::json!({
            "details": {
                "id": "4X7DhyFcCEM",
                "name": "Multi-Audio Talk",
                "description": null,
                "duration": 300,
                "thumbnail": [],
                "channel_id": "UC1234567890",
                "channel_name": "Speaker",
                "view_count": 1000,
                "keywords": [],
                "is_live": false,
                "is_live_content": false
            },
            "video_streams": [],
            "video_only_streams": [],
            "audio_streams": [
                {
                    "url": "https://cdn.example/it-auto.m4a",
                    "itag": 140,
                    "bitrate": 136000,
                    "average_bitrate": 136000,
                    "size": 1000000,
                    "index_range": null,
                    "init_range": null,
                    "duration_ms": 300000,
                    "mime": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "format": "m4a",
                    "codec": "mp4a",
                    "channels": 2,
                    "loudness_db": null,
                    "track": {
                        "id": "it.10",
                        "lang": "it",
                        "lang_name": "Italian",
                        "is_default": false,
                        "track_type": "dubbed-auto"
                    },
                    "drm_track_type": null,
                    "drm_systems": []
                },
                {
                    "url": "https://cdn.example/es-dub.m4a",
                    "itag": 140,
                    "bitrate": 134000,
                    "average_bitrate": 134000,
                    "size": 1000000,
                    "index_range": null,
                    "init_range": null,
                    "duration_ms": 300000,
                    "mime": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "format": "m4a",
                    "codec": "mp4a",
                    "channels": 2,
                    "loudness_db": null,
                    "track": {
                        "id": "es.2",
                        "lang": "es",
                        "lang_name": "Spanish",
                        "is_default": false,
                        "track_type": "dubbed"
                    },
                    "drm_track_type": null,
                    "drm_systems": []
                },
                {
                    "url": "https://cdn.example/en-orig.m4a",
                    "itag": 140,
                    "bitrate": 132000,
                    "average_bitrate": 132000,
                    "size": 1000000,
                    "index_range": null,
                    "init_range": null,
                    "duration_ms": 300000,
                    "mime": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "format": "m4a",
                    "codec": "mp4a",
                    "channels": 2,
                    "loudness_db": null,
                    "track": {
                        "id": "en-US.4",
                        "lang": "en-US",
                        "lang_name": "English (US)",
                        "is_default": true,
                        "track_type": "original"
                    },
                    "drm_track_type": null,
                    "drm_systems": []
                },
                {
                    "url": "https://cdn.example/en-desc.m4a",
                    "itag": 140,
                    "bitrate": 140000,
                    "average_bitrate": 140000,
                    "size": 1000000,
                    "index_range": null,
                    "init_range": null,
                    "duration_ms": 300000,
                    "mime": "audio/mp4; codecs=\"mp4a.40.2\"",
                    "format": "m4a",
                    "codec": "mp4a",
                    "channels": 2,
                    "loudness_db": null,
                    "track": {
                        "id": "en.9",
                        "lang": "en",
                        "lang_name": "English",
                        "is_default": false,
                        "track_type": "descriptive"
                    },
                    "drm_track_type": null,
                    "drm_systems": []
                }
            ],
            "subtitles": [],
            "expires_in_seconds": 21600,
            "valid_until": "2026-12-23T23:59:59Z",
            "hls_manifest_url": null,
            "dash_manifest_url": null,
            "preview_frames": [],
            "drm": null,
            "client_type": "ios",
            "visitor_data": null
        });
        let rp_player: rustypipe::model::VideoPlayer =
            serde_json::from_value(player_json).expect("deserialize rustypipe VideoPlayer");
        assert_eq!(audio_track_priority(None), 0);
        let vid = VideoId::try_new("4X7DhyFcCEM").expect("vid");
        let manifest = map_video_player(rp_player, &vid);
        assert_eq!(manifest.audio_streams.len(), 4);
        assert_eq!(manifest.audio_streams[0].language.as_deref(), Some("en-US"));
        assert_eq!(
            manifest.audio_streams[0].track_name.as_deref(),
            Some("English (US) (Original)")
        );
        assert_eq!(manifest.audio_streams[1].language.as_deref(), Some("es"));
        assert_eq!(manifest.audio_streams[2].language.as_deref(), Some("it"));
        assert_eq!(manifest.audio_streams[3].language.as_deref(), Some("en"));
        assert!(
            manifest
                .stream_user_agent
                .as_deref()
                .is_some_and(|ua| ua.starts_with("com.google.ios.youtube/"))
        );
    }

    #[test]
    fn innertube_comment_token_and_viewmodel_mutations_parse_cleanly() {
        let next_fixture = serde_json::json!({
            "responseContext": { "visitorData": "CgtTESTVISITOR123" },
            "contents": {
                "twoColumnWatchNextResults": {
                    "results": {
                        "results": {
                            "contents": [
                                {
                                    "itemSectionRenderer": {
                                        "sectionIdentifier": "comment-item-section",
                                        "contents": [
                                            {
                                                "continuationItemRenderer": {
                                                    "continuationEndpoint": {
                                                        "continuationCommand": {
                                                            "token": "CTOKEN_TOP_COMMENTS"
                                                        }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        })
        .to_string();
        let (tok, vd) = extract_comment_continuation_token(&next_fixture)
            .expect("parse next")
            .expect("found token");
        assert_eq!(tok, "CTOKEN_TOP_COMMENTS");
        assert_eq!(vd.as_deref(), Some("CgtTESTVISITOR123"));

        // Engagement-panel fallback when primary section is absent.
        let panel_only = serde_json::json!({
            "engagementPanels": [
                {
                    "engagementPanelSectionListRenderer": {
                        "targetId": "engagement-panel-comments-section",
                        "header": {
                            "engagementPanelTitleHeaderRenderer": {
                                "menu": {
                                    "sortFilterSubMenuRenderer": {
                                        "subMenuItems": [
                                            {
                                                "serviceEndpoint": {
                                                    "continuationCommand": {
                                                        "token": "CTOKEN_PANEL_TOP"
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                }
            ]
        })
        .to_string();
        let (panel_tok, _) = extract_comment_continuation_token(&panel_only)
            .expect("parse panel")
            .expect("found panel token");
        assert_eq!(panel_tok, "CTOKEN_PANEL_TOP");

        // Modern commentViewModel + frameworkUpdates payload (no `avatar` field on entity,
        // empty `replyCount`, compact `1.2K` likes, creator heart, and next-page token).
        let comments_fixture = serde_json::json!({
            "onResponseReceivedEndpoints": [
                {
                    "reloadContinuationItemsCommand": {
                        "continuationItems": [
                            {
                                "commentThreadRenderer": {
                                    "renderingPriority": "RENDERING_PRIORITY_PINNED_COMMENT",
                                    "commentViewModel": {
                                        "commentViewModel": {
                                            "commentId": "UgxPinned1",
                                            "commentKey": "KEY_C1",
                                            "commentSurfaceKey": "KEY_S1",
                                            "toolbarStateKey": "KEY_T1"
                                        }
                                    }
                                }
                            },
                            {
                                "continuationItemRenderer": {
                                    "continuationEndpoint": {
                                        "continuationCommand": {
                                            "token": "CTOKEN_PAGE_2"
                                        }
                                    }
                                }
                            }
                        ]
                    }
                }
            ],
            "frameworkUpdates": {
                "entityBatchUpdate": {
                    "mutations": [
                        {
                            "entityKey": "KEY_C1",
                            "payload": {
                                "commentEntityPayload": {
                                    "properties": {
                                        "commentId": "UgxPinned1",
                                        "content": { "content": "Sound teaching!" },
                                        "publishedTime": "2 days ago"
                                    },
                                    "author": {
                                        "channelId": "UC1234567890",
                                        "displayName": "@Listener",
                                        "avatarThumbnailUrl": "//yt3.ggpht.com/avatar.jpg"
                                    },
                                    "toolbar": {
                                        "likeCountNotliked": "1.2K",
                                        "replyCount": ""
                                    }
                                }
                            }
                        },
                        {
                            "entityKey": "KEY_T1",
                            "payload": {
                                "engagementToolbarStateEntityPayload": {
                                    "heartState": "TOOLBAR_HEART_STATE_HEARTED"
                                }
                            }
                        }
                    ]
                }
            }
        })
        .to_string();

        let (comments, next_page) =
            parse_innertube_comments_json(&comments_fixture).expect("parse comments");
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].id, "UgxPinned1");
        assert_eq!(comments[0].author, "@Listener");
        assert_eq!(comments[0].text, "Sound teaching!");
        assert_eq!(comments[0].like_count, 1200);
        assert_eq!(comments[0].reply_count, 0);
        assert!(comments[0].is_pinned);
        assert!(comments[0].is_hearted);
        assert_eq!(
            comments[0].author_avatar_url.as_deref(),
            Some("https://yt3.ggpht.com/avatar.jpg")
        );
        assert_eq!(next_page.as_deref(), Some("CTOKEN_PAGE_2"));
    }

    #[test]
    fn extraction_router_memory_ttl_cache_eliminates_repeat_network_round_trips() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        // Serve exactly 2 HTTP requests (one search + one video endpoint); repeated calls must
        // hit the in-memory TTL cache with zero additional network requests until cleared.
        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut s, _) = listener.accept().expect("accept");
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                let body = if line.contains("/api/v1/search") {
                    serde_json::json!([
                        { "type": "video", "videoId": "cacheVid001", "title": "Cached Result", "author": "Chan", "authorId": "UC_CACHE", "lengthSeconds": 120 }
                    ])
                    .to_string()
                } else {
                    serde_json::json!({
                        "videoId": "cacheVid001",
                        "title": "Cached Video",
                        "description": "Fast reload",
                        "author": "Chan",
                        "authorId": "UC_CACHE",
                        "lengthSeconds": 120,
                        "formatStreams": [
                            { "url": "https://cdn.example/720.mp4", "type": "video/mp4; codecs=\"avc1\"", "resolution": "720p", "fps": 30 }
                        ]
                    })
                    .to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(resp.as_bytes()).expect("write ok");
            }
        });

        let cfg = ExtractorConfig {
            primary_mode: PrimaryBackendMode::ProxyAndSidecarOnly,
            allow_sidecar_fallback: false,
            proxy_instance_url: Some(format!("http://{addr}")),
            ..ExtractorConfig::default()
        };
        let router = ExtractionRouter::new(cfg, None).expect("router");

        let filters = SearchFilters::default();
        let first_search = router.search("rust", &filters, None).expect("search 1");
        let second_search = router
            .search("  RUST  ", &filters, None)
            .expect("search 2 cached");
        assert_eq!(first_search.items.len(), 1);
        assert_eq!(second_search.items.len(), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let vid = VideoId::try_new("cacheVid001").expect("vid");
        let m1 = router.resolve_streams(&vid).expect("streams 1");
        let m2 = router.resolve_streams(&vid).expect("streams 2 cached");
        assert_eq!(m1.video_streams.len(), 1);
        assert_eq!(m2.video_streams.len(), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        // Clearing caches forces a fresh network fetch on the next lookup.
        router.clear_caches();
        let _ = router.search("rust", &filters, None).expect("search 3");
        assert_eq!(hits.load(Ordering::SeqCst), 3);

        server.join().expect("server");
        assert!(!default_rustypipe_cache_dir().as_os_str().is_empty());
    }

    #[test]
    fn prefetch_streams_populates_cache_and_coalesces_concurrent_resolve_with_single_request() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            // Brief simulated network latency so concurrent `resolve_streams` joins in-flight.
            thread::sleep(Duration::from_millis(40));
            let body = serde_json::json!({
                "videoId": "prefVid0001",
                "title": "Prefetched Video",
                "description": "Instant start",
                "author": "Speed Lab",
                "authorId": "UC_SPEED",
                "lengthSeconds": 240,
                "formatStreams": [
                    { "url": "https://cdn.example/1080.mp4", "type": "video/mp4; codecs=\"avc1\"", "resolution": "1080p", "fps": 30 }
                ]
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(resp.as_bytes()).expect("write ok");
        });

        let cfg = ExtractorConfig {
            primary_mode: PrimaryBackendMode::ProxyAndSidecarOnly,
            allow_sidecar_fallback: false,
            proxy_instance_url: Some(format!("http://{addr}")),
            ..ExtractorConfig::default()
        };
        let router = ExtractionRouter::new(cfg, None).expect("router");
        router.warmup();
        assert_eq!(
            router
                .search_suggestions_cached("   ")
                .expect("empty query"),
            Vec::<String>::new()
        );

        let vid = VideoId::try_new("prefVid0001").expect("vid");
        assert!(!router.is_stream_cached(&vid));
        router.prefetch_streams(&vid);
        // Duplicate hover while in-flight is a no-op; click immediately coalesces onto it.
        router.prefetch_streams(&vid);
        let manifest = router
            .resolve_streams(&vid)
            .expect("resolve coalesced with prefetch");
        assert_eq!(manifest.video_streams.len(), 1);
        assert!(router.is_stream_cached(&vid));
        // Repeated hover after cache fill is a 0-cost no-op.
        router.prefetch_streams(&vid);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        server.join().expect("server");

        // Preferred client promotion puts last working client first without duplicates.
        use rustypipe::client::ClientType;
        let base = [
            ClientType::Ios,
            ClientType::Android,
            ClientType::Tv,
            ClientType::Desktop,
            ClientType::Mobile,
        ];
        let promoted = prioritize_client_order(base, Some(ClientType::Tv));
        assert_eq!(
            promoted,
            [
                ClientType::Tv,
                ClientType::Ios,
                ClientType::Android,
                ClientType::Desktop,
                ClientType::Mobile,
            ]
        );
    }

    #[test]
    fn direct_innertube_player_parses_visionos_4k_multi_audio_hdr_captions_and_storyboard() {
        let vid = VideoId::try_new("4X7DhyFcCEM").expect("vid");
        let fixture = serde_json::json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": {
                "videoId": "4X7DhyFcCEM",
                "title": "4K Multi-Audio Sermon",
                "channelId": "UC1234567890",
                "author": "Ecclesia Channel",
                "lengthSeconds": "2700",
                "viewCount": "150000",
                "shortDescription": "Full lecture",
                "isLive": false,
                "thumbnail": { "thumbnails": [{ "url": "//i.ytimg.com/vi/4X7DhyFcCEM/maxresdefault.jpg", "width": 1280, "height": 720 }] }
            },
            "streamingData": {
                "expiresInSeconds": "21540",
                "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_variant/example.m3u8",
                "adaptiveFormats": [
                    {
                        "itag": 315,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=315&clen=900000000",
                        "mimeType": "video/webm; codecs=\"vp09.02.51.10\"",
                        "height": 2160,
                        "fps": 60,
                        "bitrate": 18000000,
                        "qualityLabel": "2160p60 HDR",
                        "contentLength": "900000000",
                        "colorInfo": { "transferCharacteristics": "COLOR_TRANSFER_CHARACTERISTICS_SMPTEST2084" }
                    },
                    {
                        "itag": 137,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=137&clen=565395419",
                        "mimeType": "video/mp4; codecs=\"avc1.640028\"",
                        "height": 1080,
                        "fps": 30,
                        "bitrate": 3601266,
                        "contentLength": "565395419"
                    },
                    {
                        "itag": 251,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&lang=ar",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 160000,
                        "contentLength": "48000000",
                        "audioTrack": { "id": "ar.10", "displayName": "Arabic", "audioIsDefault": false }
                    },
                    {
                        "itag": 140,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140&lang=en",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 132871,
                        "contentLength": "44364582",
                        "audioTrack": { "id": "en-US.4", "displayName": "English (US) original", "audioIsDefault": true }
                    },
                    {
                        "itag": 251,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&lang=en",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 145000,
                        "contentLength": "46000000",
                        "audioTrack": { "id": "en-US.4", "displayName": "English (US) original", "audioIsDefault": true }
                    }
                ]
            },
            "captions": {
                "playerCaptionsTracklistRenderer": {
                    "captionTracks": [
                        {
                            "baseUrl": "https://www.youtube.com/api/timedtext?v=4X7DhyFcCEM&lang=en",
                            "languageCode": "en",
                            "name": { "simpleText": "English" }
                        },
                        {
                            "baseUrl": "https://www.youtube.com/api/timedtext?v=4X7DhyFcCEM&lang=es&kind=asr",
                            "languageCode": "es",
                            "kind": "asr",
                            "name": { "runs": [{ "text": "Spanish (auto-generated)" }] }
                        }
                    ]
                }
            },
            "storyboards": {
                "playerStoryboardSpecRenderer": {
                    "spec": "https://i.ytimg.com/sb/4X7DhyFcCEM/storyboard3_L$L/$N.jpg?sqp=abc|48#27#100#10#10#0#default#rs$111|160#90#276#5#5#10000#M$M#rs$222"
                }
            }
        })
        .to_string();

        let parsed = parse_innertube_player_json(&fixture, &vid, DirectClientKind::VisionOs)
            .expect("parse visionos player");
        assert_eq!(parsed.playability_status, "OK");
        assert_eq!(
            parsed.manifest.stream_user_agent.as_deref(),
            Some(VISIONOS_USER_AGENT)
        );
        assert_eq!(parsed.manifest.video_streams.len(), 2);
        assert_eq!(parsed.manifest.video_streams[0].height, 2160);
        assert!(parsed.manifest.video_streams[0].is_hdr);
        assert_eq!(parsed.manifest.video_streams[1].height, 1080);

        // English original MP4 audio must sort ahead of higher-bitrate Arabic auto-dub.
        assert_eq!(parsed.manifest.audio_streams.len(), 3);
        assert_eq!(
            parsed.manifest.audio_streams[0].language.as_deref(),
            Some("en-US")
        );
        assert!(
            parsed.manifest.audio_streams[0]
                .mime_type
                .contains("audio/mp4")
        );
        assert_eq!(
            parsed.manifest.audio_streams[2].track_name.as_deref(),
            Some("Arabic (Auto-dubbed)")
        );

        // Video probe target picks <= 1080p stream; mid-stream offset lands at 75%.
        let vp = parsed.video_probe_target.expect("video probe target");
        assert_eq!(vp.content_length, 565_395_419);
        assert_eq!(
            compute_mid_stream_probe_offset(vp.content_length),
            Some(424_046_564)
        );
        assert_eq!(compute_mid_stream_probe_offset(1), None);

        // Captions and highest-resolution storyboard level parsed cleanly.
        assert_eq!(parsed.manifest.captions.len(), 2);
        assert!(!parsed.manifest.captions[0].is_auto_generated);
        assert!(parsed.manifest.captions[1].is_auto_generated);
        let sb = parsed.manifest.storyboard.expect("storyboard");
        assert_eq!(sb.frame_width, 160);
        assert_eq!(sb.frame_height, 90);
        assert_eq!(sb.interval_ms, 10_000);
        assert!(sb.template_url.contains("storyboard3_L1/M$M.jpg"));
        assert!(sb.template_url.contains("sigh=rs$222"));
    }

    #[test]
    fn direct_innertube_player_falls_back_from_403_visionos_to_ios_producer_preserving_metadata() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let base = format!("http://{addr}");
        let base_srv = base.clone();

        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_srv = Arc::clone(&done);
        listener.set_nonblocking(true).expect("nonblocking");

        // Serves VISIONOS (403 mid-stream probe) and IOS_PRODUCER (206 mid-stream probe),
        // draining full HTTP POST bodies before closing so Windows loopback never sends RST.
        let server = thread::spawn(move || {
            while !done_srv.load(Ordering::Acquire) {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut raw = Vec::with_capacity(2048);
                let mut buf = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut content_len: usize = 0;
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            if header_end.is_none()
                                && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                let end = pos + 4;
                                header_end = Some(end);
                                let headers = String::from_utf8_lossy(&raw[..end]);
                                for line in headers.lines() {
                                    if let Some((k, v)) = line.split_once(':')
                                        && k.trim().eq_ignore_ascii_case("content-length")
                                    {
                                        content_len = v.trim().parse::<usize>().unwrap_or(0);
                                    }
                                }
                            }
                            if let Some(end) = header_end
                                && raw.len() >= end + content_len
                            {
                                break;
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            break;
                        }
                        Err(_) => break,
                    }
                }
                let req = String::from_utf8_lossy(&raw);
                let first_line = req.lines().next().unwrap_or("");
                let is_ios_producer = req.contains("X-YouTube-Client-Name: 92")
                    || req.contains("x-youtube-client-name: 92");

                let (status, body) = if first_line.starts_with("POST /youtubei/v1/visitor_id") {
                    (
                        "200 OK",
                        r#"{"responseContext":{"visitorData":"CgtestVisitor123"}}"#.to_owned(),
                    )
                } else if first_line.starts_with("POST /youtubei/v1/player") && !is_ios_producer {
                    (
                        "200 OK",
                        serde_json::json!({
                            "playabilityStatus": { "status": "OK" },
                            "videoDetails": { "videoId": "4X7DhyFcCEM", "title": "Sermon", "lengthSeconds": "2700" },
                            "streamingData": {
                                "expiresInSeconds": "21540",
                                "adaptiveFormats": [
                                    { "itag": 137, "url": format!("{base_srv}/media/vis_vid"), "mimeType": "video/mp4; codecs=\"avc1\"", "height": 1080, "fps": 30, "bitrate": 3500000, "contentLength": "500000000" },
                                    { "itag": 140, "url": format!("{base_srv}/media/vis_aud"), "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 128000, "contentLength": "40000000" }
                                ]
                            },
                            "captions": {
                                "playerCaptionsTracklistRenderer": {
                                    "captionTracks": [{ "baseUrl": "https://www.youtube.com/api/timedtext?lang=en", "languageCode": "en", "name": { "simpleText": "English" } }]
                                }
                            },
                            "storyboards": {
                                "playerStoryboardSpecRenderer": {
                                    "spec": "https://i.ytimg.com/sb/4X7DhyFcCEM/storyboard3_L$L/$N.jpg|160#90#276#5#5#10000#M$M#rs$abc"
                                }
                            }
                        })
                        .to_string(),
                    )
                } else if first_line.starts_with("POST /youtubei/v1/player") && is_ios_producer {
                    (
                        "200 OK",
                        serde_json::json!({
                            "playabilityStatus": { "status": "OK" },
                            "videoDetails": { "videoId": "4X7DhyFcCEM", "title": "Sermon", "lengthSeconds": "2700" },
                            "streamingData": {
                                "expiresInSeconds": "21540",
                                "adaptiveFormats": [
                                    { "itag": 137, "url": format!("{base_srv}/media/prod_vid"), "mimeType": "video/mp4; codecs=\"avc1\"", "height": 1080, "fps": 30, "bitrate": 3500000, "contentLength": "500000000" },
                                    { "itag": 140, "url": format!("{base_srv}/media/prod_aud"), "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 128000, "contentLength": "40000000" }
                                ]
                            }
                        })
                        .to_string(),
                    )
                } else if first_line.starts_with("GET /media/vis_") {
                    ("403 Forbidden", String::new())
                } else if first_line.starts_with("GET /media/prod_") {
                    ("206 Partial Content", "X".to_owned())
                } else {
                    ("404 Not Found", String::new())
                };

                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Write);
            }
        });

        let player = DirectInnerTubePlayer::new(ureq::Agent::new_with_defaults())
            .with_base_url(base)
            .with_verification_mode(RangeVerificationMode::VerifyMidStream);
        let vid = VideoId::try_new("4X7DhyFcCEM").expect("vid");
        let resolved = player.resolve_player(&vid);
        done.store(true, Ordering::Release);
        server.join().expect("server");
        let resolved = resolved.expect("fallback resolution");

        assert_eq!(resolved.client_kind, DirectClientKind::IosProducer);
        assert_eq!(
            resolved.manifest.stream_user_agent.as_deref(),
            Some(IOS_PRODUCER_USER_AGENT)
        );
        assert!(
            resolved.manifest.video_streams[0]
                .url
                .ends_with("/media/prod_vid")
        );
        // Captions and storyboard captured from VISIONOS must be preserved onto IOS_PRODUCER!
        assert_eq!(resolved.manifest.captions.len(), 1);
        assert!(resolved.manifest.storyboard.is_some());
    }

    #[test]
    fn piped_instance_client_and_router_protocol_dispatch_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.starts_with("GET /streams/") {
                    serde_json::json!({
                        "title": "Piped Architecture Lecture",
                        "description": "Piped REST backend test",
                        "uploader": "Ecclesia Studio",
                        "uploaderUrl": "/channel/UCPIPED123",
                        "uploaderVerified": true,
                        "duration": 600,
                        "views": 12000,
                        "likes": 850,
                        "livestream": false,
                        "videoStreams": [
                            { "url": "https://piped.cdn/1080.mp4", "mimeType": "video/mp4", "codec": "avc1.640028", "height": 1080, "fps": 60, "bitrate": 4000000, "quality": "1080p60", "videoOnly": true }
                        ],
                        "audioStreams": [
                            { "url": "https://piped.cdn/aud.m4a", "mimeType": "audio/mp4", "codec": "mp4a.40.2", "bitrate": 128000, "audioTrackLocale": "en", "audioTrackName": "English (Original)" }
                        ],
                        "subtitles": [
                            { "url": "https://piped.cdn/en.vtt", "code": "en", "name": "English", "autoGenerated": false }
                        ]
                    })
                    .to_string()
                } else if first_line.starts_with("GET /search") {
                    serde_json::json!({
                        "items": [
                            { "type": "stream", "url": "/watch?v=pipedVid001", "title": "Piped Result", "uploaderName": "Ecclesia Studio", "uploaderUrl": "/channel/UCPIPED123", "duration": 300, "views": 5000 }
                        ],
                        "nextpage": "page2tok"
                    })
                    .to_string()
                } else {
                    serde_json::json!([
                        { "url": "/watch?v=pipedVid001", "title": "Trending Piped", "uploaderName": "Ecclesia Studio", "uploaderUrl": "/channel/UCPIPED123", "duration": 180, "views": 9000 }
                    ])
                    .to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let cfg = ExtractorConfig {
            primary_mode: PrimaryBackendMode::ProxyAndSidecarOnly,
            allow_sidecar_fallback: false,
            proxy_instance_protocol: ecclesia_tube_core::ProxyInstanceProtocol::Piped,
            piped_instance_url: Some(format!("http://{addr}")),
            ..ExtractorConfig::default()
        };
        let router = ExtractionRouter::new(cfg, None).expect("router");
        let vid = VideoId::try_new("pipedVid001").expect("vid");
        let manifest = router.resolve_streams(&vid).expect("piped streams");
        assert_eq!(manifest.video_streams.len(), 1);
        assert_eq!(manifest.video_streams[0].fps, 60);
        assert_eq!(manifest.audio_streams.len(), 1);
        assert_eq!(manifest.captions.len(), 1);

        let search = router
            .search("rust", &SearchFilters::default(), None)
            .expect("piped search");
        assert_eq!(search.items.len(), 1);
        assert_eq!(search.continuation.as_deref(), Some("page2tok"));

        let health = router.probe_proxy_instances();
        assert_eq!(health.len(), 1);
        assert!(health[0].healthy);
        server.join().expect("server");
    }

    #[test]
    fn innertube_extra_parses_live_chat_heatmap_community_posts_hashtags_and_tabs() {
        // 1. Live Chat continuation + VOD replay message parsing
        let next_chat = serde_json::json!({
            "contents": {
                "twoColumnWatchNextResults": {
                    "conversationBar": {
                        "liveChatRenderer": {
                            "continuations": [{
                                "liveChatReplayContinuationData": { "continuation": "replay_tok_1" }
                            }]
                        }
                    }
                }
            },
            "frameworkUpdates": {
                "entityBatchUpdate": {
                    "mutations": [{
                        "payload": {
                            "macroMarkersListEntity": {
                                "markersList": {
                                    "markerType": "MARKER_TYPE_HEATMAP",
                                    "markers": [
                                        { "startMillis": "0", "durationMillis": "10000", "intensityScoreNormalized": 0.25 },
                                        { "startMillis": "10000", "durationMillis": "10000", "intensityScoreNormalized": 0.95 }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        })
        .to_string();
        let (tok, mode) = extract_live_chat_continuation(&next_chat)
            .expect("parse next")
            .expect("chat token");
        assert_eq!(tok, "replay_tok_1");
        assert_eq!(mode, LiveChatMode::Replay);

        let heatmap = parse_innertube_heatmap_json(&next_chat).expect("parse heatmap");
        assert_eq!(heatmap.len(), 2);
        assert!((heatmap[1].start_secs - 10.0).abs() < 1e-6);
        assert!((heatmap[1].intensity - 0.95).abs() < 1e-4);

        let replay_payload = serde_json::json!({
            "continuationContents": {
                "liveChatContinuation": {
                    "actions": [{
                        "replayChatItemAction": {
                            "videoOffsetTimeMsec": "65000",
                            "actions": [{
                                "addChatItemAction": {
                                    "item": {
                                        "liveChatPaidMessageRenderer": {
                                            "id": "msg-1",
                                            "authorName": { "simpleText": "Pastor John" },
                                            "authorExternalChannelId": "UC_PASTOR",
                                            "message": { "runs": [{ "text": "Great question!" }] },
                                            "timestampText": { "simpleText": "1:05" },
                                            "purchaseAmountText": { "simpleText": "$5.00" },
                                            "authorBadges": [{
                                                "liveChatAuthorBadgeRenderer": {
                                                    "icon": { "iconType": "OWNER" },
                                                    "tooltip": "Owner"
                                                }
                                            }]
                                        }
                                    }
                                }
                            }]
                        }
                    }],
                    "continuations": [{ "liveChatReplayContinuationData": { "continuation": "replay_tok_2" } }]
                }
            }
        })
        .to_string();
        let page = parse_innertube_live_chat_json(&replay_payload, LiveChatMode::Replay)
            .expect("parse chat");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].video_offset_secs, Some(65));
        assert!(page.entries[0].is_owner);
        assert_eq!(page.entries[0].highlight_badge.as_deref(), Some("$5.00"));
        assert_eq!(page.continuation.as_deref(), Some("replay_tok_2"));

        // 2. Community posts with poll + multi-image carousel
        let posts_json = serde_json::json!({
            "contents": {
                "backstagePostRenderer": {
                    "postId": "UgkxPost123",
                    "authorText": { "runs": [{ "text": "Ecclesia Studio" }] },
                    "authorEndpoint": { "browseEndpoint": { "browseId": "UC_ECC" } },
                    "contentText": { "runs": [{ "text": "Which topic next week?" }] },
                    "publishedTimeText": { "runs": [{ "text": "2 days ago" }] },
                    "voteCount": { "simpleText": "1.2K" },
                    "backstageAttachment": {
                        "pollRenderer": {
                            "choices": [
                                { "text": { "runs": [{ "text": "Church History" }] } },
                                { "text": { "runs": [{ "text": "Biblical Greek" }] } }
                            ]
                        }
                    }
                }
            }
        })
        .to_string();
        let posts = parse_innertube_community_posts_json(&posts_json, None).expect("parse posts");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].post_id, "UgkxPost123");
        assert_eq!(posts[0].like_count, Some(1_200));
        assert_eq!(
            posts[0].poll_choices,
            vec!["Church History", "Biblical Greek"]
        );

        // 3. Channel tabs, resolve_url, hashtags, and playlists
        assert_eq!(normalize_hashtag("  ##RustLang "), "RustLang");
        let tabs_json = serde_json::json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [
                        { "tabRenderer": { "title": "Podcasts", "endpoint": { "browseEndpoint": { "params": "POD_PARAM" }, "commandMetadata": { "webCommandMetadata": { "url": "/@ecc/podcasts" } } } } }
                    ]
                }
            }
        })
        .to_string();
        assert_eq!(
            find_channel_tab_params(&tabs_json, &["Podcasts"], &["/podcasts"]).as_deref(),
            Some("POD_PARAM")
        );
        let resolve_json =
            r#"{"endpoint":{"browseEndpoint":{"browseId":"FEhashtag","params":"TAG_P"}}}"#;
        assert_eq!(
            extract_browse_endpoint_from_resolve_url(resolve_json).expect("resolve"),
            Some(("FEhashtag".to_owned(), Some("TAG_P".to_owned())))
        );
        let playlists_json = serde_json::json!({
            "items": [{
                "gridPlaylistRenderer": {
                    "playlistId": "PL_POD_1",
                    "title": { "simpleText": "Weekly Podcast" },
                    "videoCount": "24"
                }
            }]
        })
        .to_string();
        let playlists = parse_innertube_playlists_json(&playlists_json).expect("playlists");
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].item_count, 24);
    }

    #[test]
    fn rustypipe_proxy_builder_validates_socks5h_http_and_bypass_hosts() {
        let mut settings = ProxySettings {
            enabled: true,
            protocol: ProxyProtocol::Socks5h,
            host: "127.0.0.1".to_owned(),
            port: 9050,
            username: Some("toruser".to_owned()),
            password: None,
            bypass_hosts: vec!["localhost".to_owned(), "127.0.0.1".to_owned()],
            ..ProxySettings::default()
        };
        let creds = ProxyCredentials::new(Some("secret".to_owned()));
        let rq_proxy = crate::proxy::build_reqwest_proxy(&settings, Some(&creds))
            .expect("socks5h reqwest proxy");
        assert!(rq_proxy.is_some());

        settings.enabled = false;
        assert!(
            crate::proxy::build_reqwest_proxy(&settings, None)
                .expect("disabled proxy")
                .is_none()
        );
    }

    #[test]
    fn explore_hub_parser_handles_video_renderer_video_card_and_music_lockup_and_interleaves() {
        let hub_json = serde_json::json!({
            "items": [
                {
                    "videoRenderer": {
                        "videoId": "newsVid0001",
                        "title": { "runs": [{ "text": "Evening World Briefing" }] },
                        "ownerText": { "runs": [{ "text": "Global News", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCnews001" } } }] },
                        "lengthText": { "simpleText": "12:34" },
                        "viewCountText": { "simpleText": "450K views" }
                    }
                },
                {
                    "videoCardRenderer": {
                        "videoId": "gameVid0001",
                        "title": { "runs": [{ "text": "Championship Gameplay" }] },
                        "bylineText": { "runs": [{ "text": "Arena Games", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCgame001" } } }] },
                        "metadataText": { "simpleText": "1.2M views" },
                        "thumbnailOverlays": [{ "thumbnailOverlayTimeStatusRenderer": { "text": { "simpleText": "4:05" } } }]
                    }
                },
                {
                    "lockupViewModel": {
                        "contentId": "musicVid001",
                        "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
                        "contentImage": {
                            "thumbnailViewModel": {
                                "image": { "sources": [{ "url": "https://i.ytimg.com/vi/musicVid001/hq720.jpg" }] },
                                "overlays": [{
                                    "thumbnailBottomOverlayViewModel": {
                                        "badges": [{ "thumbnailBadgeViewModel": { "text": "3:20" } }]
                                    }
                                }]
                            }
                        },
                        "metadata": {
                            "lockupMetadataViewModel": {
                                "title": { "content": "Symphony Live Session" },
                                "metadata": {
                                    "contentMetadataViewModel": {
                                        "metadataRows": [
                                            { "metadataParts": [{ "text": { "content": "Chamber Orchestra" } }] },
                                            { "metadataParts": [{ "text": { "content": "2.5M views" } }] }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                },
                {
                    "lockupViewModel": {
                        "contentId": "PLskipThisPlaylist",
                        "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                        "metadata": { "lockupMetadataViewModel": { "title": { "content": "Playlist Should Be Skipped" } } }
                    }
                }
            ]
        })
        .to_string();

        let parsed = parse_innertube_video_grid_json(&hub_json).expect("explore hub parse");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].id.as_str(), "newsVid0001");
        assert_eq!(parsed[0].duration_secs, Some(754));
        assert_eq!(parsed[0].view_count, Some(450_000));
        assert_eq!(parsed[1].id.as_str(), "gameVid0001");
        assert_eq!(parsed[1].channel_name, "Arena Games");
        assert_eq!(parsed[1].duration_secs, Some(245));
        assert_eq!(parsed[1].view_count, Some(1_200_000));
        assert_eq!(parsed[2].id.as_str(), "musicVid001");
        assert_eq!(parsed[2].channel_name, "Chamber Orchestra");
        assert_eq!(parsed[2].duration_secs, Some(200));
        assert_eq!(parsed[2].view_count, Some(2_500_000));

        let trending = interleave_explore_videos(
            vec![
                vec![parsed[0].clone()],
                vec![parsed[1].clone(), parsed[2].clone()],
            ],
            false,
        );
        assert_eq!(trending[0].id.as_str(), "newsVid0001");
        assert_eq!(trending[1].id.as_str(), "gameVid0001");
        assert_eq!(trending[2].id.as_str(), "musicVid001");

        let popular = interleave_explore_videos(vec![parsed], true);
        assert_eq!(popular[0].id.as_str(), "musicVid001");
        assert_eq!(popular[1].id.as_str(), "gameVid0001");
        assert_eq!(popular[2].id.as_str(), "newsVid0001");
        assert_eq!(ExploreCategory::ALL.len(), 6);
        assert_eq!(ExploreCategory::All.destination_browse_ids().len(), 5);
    }

    #[test]
    fn channel_2026_lockups_shorts_playlists_home_and_remote_playlist_parse_with_continuations() {
        let cid = ChannelId::try_new("UCEwpTUF-FDHQwzcDx3eZ3hQ").expect("cid");

        // 1. Channel Videos lockup (metadata row 0 has views/time, NO channel name -> fallback used)
        let videos_json = serde_json::json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "richGridRenderer": {
                                    "contents": [
                                        {
                                            "richItemRenderer": {
                                                "content": {
                                                    "lockupViewModel": {
                                                        "contentId": "CROsRH_tC9k",
                                                        "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
                                                        "contentImage": {
                                                            "thumbnailViewModel": {
                                                                "image": { "sources": [{ "url": "https://i.ytimg.com/vi/CROsRH_tC9k/hq720.jpg" }] },
                                                                "overlays": [{
                                                                    "thumbnailBottomOverlayViewModel": {
                                                                        "badges": [{ "thumbnailBadgeViewModel": { "text": "1:45:10" } }]
                                                                    }
                                                                }]
                                                            }
                                                        },
                                                        "metadata": {
                                                            "lockupMetadataViewModel": {
                                                                "title": { "content": "Conference Day 3 Evening" },
                                                                "metadata": {
                                                                    "contentMetadataViewModel": {
                                                                        "metadataRows": [{
                                                                            "metadataParts": [
                                                                                { "text": { "content": "2.8K views" } },
                                                                                { "text": { "content": "1 month ago" } }
                                                                            ]
                                                                        }]
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": {
                                                        "token": "tok_videos_page_2",
                                                        "request": "CONTINUATION_REQUEST_TYPE_BROWSE"
                                                    }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        })
        .to_string();
        let vpage = parse_innertube_channel_videos_page_json(
            &videos_json,
            &cid,
            "Creator Name",
            FeedKind::Videos,
        )
        .expect("parse videos page");
        assert_eq!(vpage.items.len(), 1);
        assert_eq!(vpage.items[0].video.id.as_str(), "CROsRH_tC9k");
        assert_eq!(vpage.items[0].video.channel_id, cid);
        assert_eq!(vpage.items[0].video.channel_name, "Creator Name");
        assert_eq!(vpage.items[0].video.duration_secs, Some(6310));
        assert_eq!(vpage.items[0].video.view_count, Some(2_800));
        assert!(vpage.items[0].video.published_unix.is_some());
        assert_eq!(vpage.continuation.as_deref(), Some("tok_videos_page_2"));

        // Relative timestamp parser produces deterministic chronological ordering across channels
        let now = 1_800_000_000_i64;
        assert_eq!(parse_relative_time_unix("just now", now), Some(now));
        assert_eq!(
            parse_relative_time_unix("3 hours ago", now),
            Some(now - 3 * 3_600)
        );
        assert_eq!(
            parse_relative_time_unix("Streamed 1 day ago", now),
            Some(now - 86_400)
        );
        assert_eq!(
            parse_relative_time_unix("2 weeks ago", now),
            Some(now - 14 * 86_400)
        );
        assert_eq!(
            parse_relative_time_unix("1 month ago", now),
            Some(now - 30 * 86_400)
        );
        assert_eq!(parse_relative_time_unix("2.8K views", now), None);

        // 2. Channel Shorts shortsLockupViewModel + continuation
        let shorts_json = serde_json::json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "richGridRenderer": {
                                    "contents": [
                                        {
                                            "richItemRenderer": {
                                                "content": {
                                                    "shortsLockupViewModel": {
                                                        "entityId": "shorts-shelf-item-tFICnecuLQg",
                                                        "onTap": {
                                                            "innertubeCommand": {
                                                                "reelWatchEndpoint": { "videoId": "tFICnecuLQg" }
                                                            }
                                                        },
                                                        "overlayMetadata": {
                                                            "primaryText": { "content": "Short Highlight Clip" },
                                                            "secondRow": {
                                                                "metadataParts": [{ "text": { "content": "1.2K views" } }]
                                                            }
                                                        },
                                                        "thumbnailViewModel": {
                                                            "thumbnailViewModel": {
                                                                "image": { "sources": [{ "url": "https://i.ytimg.com/vi/tFICnecuLQg/oar3.jpg" }] }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": { "token": "tok_shorts_2" }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        })
        .to_string();
        let spage = parse_innertube_channel_videos_page_json(
            &shorts_json,
            &cid,
            "Creator Name",
            FeedKind::Shorts,
        )
        .expect("parse shorts page");
        assert_eq!(spage.items.len(), 1);
        assert_eq!(spage.items[0].video.id.as_str(), "tFICnecuLQg");
        assert_eq!(spage.items[0].video.kind, FeedKind::Shorts);
        assert_eq!(spage.items[0].video.channel_name, "Creator Name");
        assert_eq!(spage.items[0].video.view_count, Some(1_200));
        assert_eq!(spage.continuation.as_deref(), Some("tok_shorts_2"));

        // 3. Channel Playlists & Podcasts lockupViewModel with badge video/episode counts + continuation
        let playlists_json = serde_json::json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "itemSectionRenderer": {
                                            "contents": [{
                                                "gridRenderer": {
                                                    "items": [
                                                        {
                                                            "lockupViewModel": {
                                                                "contentId": "PLVflNnaHsFWQ",
                                                                "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                                                                "contentImage": {
                                                                    "collectionThumbnailViewModel": {
                                                                        "primaryThumbnail": {
                                                                            "thumbnailViewModel": {
                                                                                "image": {
                                                                                    "sources": [
                                                                                        { "url": "https://i.ytimg.com/vi/plCover0001/mqdefault.jpg" },
                                                                                        { "url": "https://i.ytimg.com/vi/plCover0001/hqdefault.jpg" }
                                                                                    ]
                                                                                },
                                                                                "overlays": [{
                                                                                    "thumbnailOverlayBadgeViewModel": {
                                                                                        "thumbnailBadges": [{
                                                                                            "thumbnailBadgeViewModel": { "text": "5 videos" }
                                                                                        }]
                                                                                    }
                                                                                }]
                                                                            }
                                                                        }
                                                                    }
                                                                },
                                                                "metadata": {
                                                                    "lockupMetadataViewModel": {
                                                                        "title": { "content": "Conference 2026 Series" }
                                                                    }
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "lockupViewModel": {
                                                                "contentId": "PLrAXtmErZgOdP",
                                                                "contentType": "LOCKUP_CONTENT_TYPE_PODCAST",
                                                                "contentImage": {
                                                                    "collectionThumbnailViewModel": {
                                                                        "primaryThumbnail": {
                                                                            "thumbnailViewModel": {
                                                                                "overlays": [{
                                                                                    "thumbnailOverlayBadgeViewModel": {
                                                                                        "thumbnailBadges": [{
                                                                                            "thumbnailBadgeViewModel": { "text": "452 episodes" }
                                                                                        }]
                                                                                    }
                                                                                }]
                                                                            }
                                                                        }
                                                                    }
                                                                },
                                                                "rendererContext": {
                                                                    "commandContext": {
                                                                        "onTap": {
                                                                            "innertubeCommand": {
                                                                                "watchEndpoint": { "videoId": "podCover001" }
                                                                            }
                                                                        }
                                                                    }
                                                                },
                                                                "metadata": {
                                                                    "lockupMetadataViewModel": {
                                                                        "title": { "content": "Full Podcast Archive" }
                                                                    }
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "continuationItemRenderer": {
                                                                "continuationEndpoint": {
                                                                    "continuationCommand": { "token": "tok_pl_2" }
                                                                }
                                                            }
                                                        }
                                                    ]
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        })
        .to_string();
        let ppage = parse_innertube_playlists_page_json(&playlists_json).expect("playlists page");
        assert_eq!(ppage.items.len(), 2);
        assert_eq!(ppage.items[0].id.as_str(), "PLVflNnaHsFWQ");
        assert_eq!(ppage.items[0].item_count, 5);
        assert_eq!(
            ppage.items[0].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/vi/plCover0001/hqdefault.jpg")
        );
        assert_eq!(ppage.items[1].id.as_str(), "PLrAXtmErZgOdP");
        assert_eq!(ppage.items[1].item_count, 452);
        assert_eq!(
            ppage.items[1].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/vi/podCover001/hqdefault.jpg")
        );
        assert_eq!(ppage.continuation.as_deref(), Some("tok_pl_2"));

        // 4. Remote Playlist (VL<playlistId>) 2026 pageHeaderRenderer + lockupViewModel
        let pl_id = PlaylistId::try_new("PLVflNnaHsFWQ").expect("pl_id");
        let remote_pl_json = serde_json::json!({
            "header": {
                "pageHeaderRenderer": {
                    "pageTitle": "Conference 2026 Series",
                    "content": {
                        "pageHeaderViewModel": {
                            "heroImage": {
                                "contentPreviewImageViewModel": {
                                    "image": {
                                        "sources": [{ "url": "https://i.ytimg.com/vi/nxrZ6Ybtyog/hqdefault.jpg" }]
                                    }
                                }
                            },
                            "metadata": {
                                "contentMetadataViewModel": {
                                    "metadataRows": [
                                        { "metadataParts": [{ "text": { "content": "Playlist" } }, { "text": { "content": "5 videos" } }] }
                                    ]
                                }
                            }
                        }
                    }
                }
            },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "itemSectionRenderer": {
                                            "contents": [{
                                                "lockupViewModel": {
                                                    "contentId": "nxrZ6Ybtyog",
                                                    "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
                                                    "metadata": {
                                                        "lockupMetadataViewModel": {
                                                            "title": { "content": "Session 1 Keynote" },
                                                            "image": {
                                                                "decoratedAvatarViewModel": {
                                                                    "a11yLabel": "Go to channel Creator Name"
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        })
        .to_string();
        let rpl = parse_innertube_remote_playlist_page_json(&remote_pl_json, &pl_id, 0)
            .expect("remote playlist page");
        assert_eq!(rpl.summary.title, "Conference 2026 Series");
        assert_eq!(rpl.summary.item_count, 5);
        assert_eq!(
            rpl.summary.thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/vi/nxrZ6Ybtyog/hqdefault.jpg")
        );
        assert_eq!(rpl.entries.len(), 1);
        assert_eq!(rpl.entries[0].video.channel_name, "Creator Name");

        // 5. Channel Home extracts both videos and playlists
        let home_data =
            parse_innertube_channel_home_json(&playlists_json, &cid, "Creator Name").expect("home");
        assert_eq!(home_data.playlists.len(), 2);

        // 6. Streaming ureq agent constructs without global timeout
        let _streaming = build_streaming_ureq_agent(None, None).expect("streaming ureq agent");
    }
}
