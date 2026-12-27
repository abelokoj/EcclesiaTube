//! Cross-crate end-to-end integration tests exercising core, store, sync, extract, enrich,
//! downloads, packs, pure-native `libmpv` player, loopback range-chunking stream proxy,
//! Windows Direct2D `player-win`, and platform together with zero external network calls.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ecclesia_tube_core::{
    AppIconStyle, AppSettings, AudioEnhancementSettings, AudioStream, ChannelFilterOverride,
    ChannelId, DownloadId, DownloadKind, DownloadStatus, EnrichmentSettings, FeedKind, FolderId,
    HistoryEntry, ICON_VARIANT_COUNT, MediaQuality, PlayerEngineKind, PlayerEnhancementSettings,
    PlayerSettings, PlaylistEntry, PlaylistId, PlaylistSummary, Profile, ProfileId,
    QueueInsertPosition, QueueLoopMode, QueueShuffleMode, SponsorAction, SponsorCategory,
    SponsorCategoryRule, SponsorSegment, StoryboardSpec, StreamFormatMode, StreamManifest,
    Subscription, SubscriptionFolder, SyncTransportKind, TranscriptCue, VideoCodecPreference,
    VideoFilterPreset, VideoId, VideoRotation, VideoStream, VideoSummary, VideoTransformSettings,
    WatchQueue,
};
use ecclesia_tube_downloads::{
    DownloadEvent, DownloadManager, DownloadManagerConfig, DownloadRequest,
};
use ecclesia_tube_enrich::{
    ChapterSourceKind, DeArrowDisplayMode, DeArrowScope, EnrichmentHub, ResolvedVideoBranding,
    SponsorChapterSegment, SponsorDecision, SponsorPlaybackTracker, StoryboardCalculator,
    active_chapter_index, parse_transcript, resolve_chapters, video_hash_prefix,
};
use ecclesia_tube_extract::{
    extract_comment_continuation_token, parse_atom_feed, parse_innertube_comments_json,
    parse_ytdlp_video_json,
};
use ecclesia_tube_packs::{
    BinarySearchPolicy, MAINTAINER_ED25519_PUBLIC_KEY, PackManager, maintainer_verifying_key,
    sha256_hex,
};
use ecclesia_tube_platform::{
    DeepLinkTarget, OsMediaMetadata, SleepInhibitKind, SleepInhibitor, active_icon,
    distinct_user_icon_filename, parse_deep_link, set_active_icon_quiet, to_souvlaki_metadata,
};
use ecclesia_tube_player::{
    DEFAULT_AUDIO_PROXY_CHUNK_BYTES, DEFAULT_PROXY_CHUNK_BYTES, MpvConfig, MpvRenderEngine,
    PlayerRouter, StreamProxy, build_mpv_audio_filter_chain, build_mpv_video_filter_chain,
    compute_sw_render_dimensions, encode_bgra_to_png, select_best_video_stream,
    select_media_streams_with_prefs,
};
use ecclesia_tube_store::{
    ALL_CHANNELS_PROFILE_ID, DuplicatePolicy, ExchangeFormat, FAVORITES_PLAYLIST_ID, FolderScope,
    FtsEntityKind, ParentalLockPolicy, ParentalVerificationOutcome, QuickBookmarkOutcome, Store,
    StoredChannelOverride,
};
use ecclesia_tube_sync::{
    KdfProfile, LocalFolderTransport, LogicalClock, SyncConfig, SyncCoordinator, SyncState,
    SyncedSubscription,
};

fn sample_video(
    id: &str,
    title: &str,
    channel_id: &str,
    duration_secs: Option<u64>,
) -> VideoSummary {
    VideoSummary {
        id: VideoId::try_new(id).expect("valid video id"),
        title: title.to_owned(),
        channel_id: ChannelId::try_new(channel_id).expect("valid channel id"),
        channel_name: format!("Channel {channel_id}"),
        duration_secs,
        view_count: Some(12_345),
        published_unix: Some(1_766_000_000),
        thumbnail_url: Some(format!("https://img.example/{id}.jpg")),
        kind: FeedKind::Videos,
        is_live: false,
        is_upcoming: false,
    }
}

#[test]
fn core_store_and_encrypted_crdt_sync_converge_without_leaking_parental_secrets() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store_a = Store::open(dir.path().join("device_a.db")).expect("open store A");
    let all_id = ProfileId::try_new(ALL_CHANNELS_PROFILE_ID).expect("all profile");
    let study_id = ProfileId::try_new("study").expect("study profile");

    store_a
        .create_profile(&Profile {
            id: study_id.clone(),
            name: "Study".to_owned(),
            badge_color_hex: "#2563EB".to_owned(),
            is_all_channels: false,
            kind: ecclesia_tube_core::WorkspaceKind::Online,
            created_at_unix: 100,
        })
        .expect("create study profile");

    let parent_folder = FolderId::try_new("folder-systems").expect("parent folder");
    let child_folder = FolderId::try_new("folder-rust").expect("child folder");
    store_a
        .create_folder(&SubscriptionFolder {
            id: parent_folder.clone(),
            profile_id: study_id.clone(),
            parent_id: None,
            name: "Systems".to_owned(),
            sort_order: 1,
        })
        .expect("create parent folder");
    store_a
        .create_folder(&SubscriptionFolder {
            id: child_folder.clone(),
            profile_id: study_id.clone(),
            parent_id: Some(parent_folder.clone()),
            name: "Rust".to_owned(),
            sort_order: 1,
        })
        .expect("create child folder");

    let cid = ChannelId::try_new("UC_e2e_rust_01").expect("channel id");
    let sub = Subscription {
        channel_id: cid.clone(),
        channel_name: "Rust Graphics Lab".to_owned(),
        avatar_url: None,
        subscriber_count: Some(14_300),
        folder_id: Some(child_folder.clone()),
        rss_etag: Some("\"etag-e2e\"".to_owned()),
        subscribed_at_unix: 150,
    };
    store_a
        .upsert_subscription(&study_id, &sub)
        .expect("subscribe");
    store_a
        .set_channel_override(&StoredChannelOverride {
            filter: ChannelFilterOverride {
                channel_id: cid.clone(),
                playback_rate: Some(1.5),
                exclude_sponsorblock: true,
                hide_shorts: Some(true),
                hide_live: None,
                bypass_title_filters: false,
                bypass_duration_filters: false,
            },
            rss_etag: Some("\"etag-e2e\"".to_owned()),
            rss_last_modified: None,
            updated_at_unix: 155,
        })
        .expect("save channel override");

    // Recursive nested folder query resolves channel assigned to child folder.
    let recursive = store_a
        .list_channels_in_folder(&study_id, &parent_folder, FolderScope::IncludeDescendants)
        .expect("list descendants");
    assert_eq!(recursive.len(), 1);
    assert!(
        store_a
            .is_subscribed(&all_id, &cid)
            .expect("superset check")
    );

    // Playlists, quick-bookmark, ephemeral Watch Queue, history, transcripts, FTS5.
    let pl_id = PlaylistId::try_new("pl-e2e").expect("playlist id");
    let fav_id = PlaylistId::try_new(FAVORITES_PLAYLIST_ID).expect("fav id");
    store_a
        .create_playlist(&PlaylistSummary {
            id: pl_id.clone(),
            title: "DirectComposition Notes".to_owned(),
            description: "Hardware video pipeline".to_owned(),
            item_count: 0,
            thumbnail_url: None,
            is_local: true,
            is_protected: false,
            updated_at_unix: 160,
        })
        .expect("create playlist");

    let video = sample_video(
        "e2eVid00001",
        "Zero-Airspace Video",
        cid.as_str(),
        Some(900),
    );
    assert!(
        store_a
            .add_playlist_item(
                &pl_id,
                &PlaylistEntry {
                    entry_id: "entry-e2e-1".to_owned(),
                    video: video.clone(),
                    position: 0,
                    added_at_unix: 161,
                },
                DuplicatePolicy::SkipIfPresent,
            )
            .expect("add playlist entry")
    );
    assert_eq!(
        store_a
            .quick_bookmark_video(&video, &fav_id, 162)
            .expect("quick bookmark"),
        QuickBookmarkOutcome::Added
    );

    let mut queue = WatchQueue::new();
    queue.enqueue(
        video.clone(),
        QueueInsertPosition::AppendLast,
        Some("Subscriptions".to_owned()),
        170,
    );
    queue.set_loop_mode(QueueLoopMode::RepeatAll);
    queue.set_shuffle(QueueShuffleMode::Linear, 0);
    store_a.save_watch_queue(&queue, 171).expect("save queue");
    assert_eq!(store_a.load_watch_queue().expect("load queue").len(), 1);

    let history_entry = HistoryEntry {
        video: video.clone(),
        progress_secs: 240,
        watched_at_unix: 200,
        last_playlist_id: Some(pl_id.clone()),
    };
    store_a
        .record_watch_history(&history_entry)
        .expect("record history");
    store_a
        .save_transcript(
            &video.id,
            "en",
            &video.title,
            &[TranscriptCue {
                start_secs: 10.0,
                duration_secs: 5.0,
                text: "SwapChainForComposition renders smoothly under custom NSH overlays"
                    .to_owned(),
            }],
            210,
        )
        .expect("save transcript");
    let fts_hits = store_a
        .search_fts_scoped("SwapChainForComposition", &[FtsEntityKind::Transcript], 10)
        .expect("fts search");
    assert_eq!(fts_hits.len(), 1);
    assert_eq!(fts_hits[0].entity_id, video.id.as_str());

    // Parental Argon2id lock + cooldown + full-backup secret redaction.
    store_a
        .set_parental_passphrase("sanctuary-secret-pass", 220)
        .expect("set parental passphrase");
    let lock_policy = ParentalLockPolicy::default();
    assert_eq!(
        store_a
            .verify_parental_unlock("sanctuary-secret-pass", &lock_policy, 225)
            .expect("verify parental"),
        ParentalVerificationOutcome::Verified
    );

    let mut settings_a = AppSettings::default();
    settings_a.appearance.app_icon = AppIconStyle::AluminumAmethyst;
    settings_a.parental.passphrase_hash = Some("$argon2id$must-never-leak".to_owned());
    store_a.save_settings(&settings_a).expect("save settings");

    let backup_zip = store_a
        .export_full_backup_bytes(230)
        .expect("export full backup");
    let backup_lossy = String::from_utf8_lossy(&backup_zip);
    assert!(!backup_lossy.contains("sanctuary-secret-pass"));
    assert!(!backup_lossy.contains("must-never-leak"));

    let opml = store_a
        .export_subscriptions(&study_id, ExchangeFormat::Opml)
        .expect("export opml");
    let store_restored = Store::open_in_memory().expect("open restored store");
    let report = store_restored
        .import_subscriptions(&all_id, ExchangeFormat::Opml, &opml, 240)
        .expect("import opml");
    assert_eq!(report.subscriptions_imported, 1);

    // Encrypted ECSP v1 CRDT sync across two devices via LocalFolderTransport.
    let sync_dir = dir.path().join("sync_vault");
    let transport = LocalFolderTransport::new(sync_dir.clone());
    let mut coord_a = SyncCoordinator::new(SyncConfig {
        transport: SyncTransportKind::LocalFolder,
        folder_path: Some(sync_dir.clone()),
        webdav_url: None,
        device_name: "desktop-studio".to_owned(),
    })
    .with_kdf_profile(KdfProfile::Interactive);
    let mut coord_b = SyncCoordinator::new(SyncConfig {
        transport: SyncTransportKind::LocalFolder,
        folder_path: Some(sync_dir),
        webdav_url: None,
        device_name: "laptop-travel".to_owned(),
    })
    .with_kdf_profile(KdfProfile::Interactive);

    let mut clock_a = LogicalClock::new("desktop-studio");
    let mut state_a = SyncState::new();
    state_a.put_subscription(
        SyncedSubscription {
            profile_id: study_id,
            subscription: sub,
            folder_ids: vec![child_folder],
            channel_override: None,
        },
        &mut clock_a,
        300,
    );
    state_a.put_history_entry(history_entry, &mut clock_a, 301);
    state_a
        .apply_app_settings(&settings_a, &mut clock_a, 302)
        .expect("apply settings to CRDT");

    coord_a
        .push_state(&transport, &state_a, "e2e-sync-passphrase", 305)
        .expect("push state A");

    let mut clock_b = LogicalClock::new("laptop-travel");
    let mut state_b = SyncState::new();
    let merged = coord_b
        .pull_and_merge(
            &transport,
            &mut state_b,
            &mut clock_b,
            "e2e-sync-passphrase",
            310,
        )
        .expect("pull state B");
    assert_eq!(merged.subscriptions_merged, 1);
    assert_eq!(merged.history_merged, 1);

    let materialized = state_b
        .materialize_app_settings(&AppSettings::default())
        .expect("materialize synced settings");
    assert_eq!(
        materialized.appearance.app_icon,
        AppIconStyle::AluminumAmethyst
    );
    assert!(materialized.parental.passphrase_hash.is_none());
}

#[test]
fn extract_enrich_packs_and_downloads_pipeline_works_end_to_end() {
    // 1. Atom/RSS feed parsing, yt-dlp single-json parsing, and resilient InnerTube comment parsing.
    let ch_id = ChannelId::try_new("UC_pipeline_01").expect("channel id");
    let atom_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns:media="http://search.yahoo.com/mrss/">
          <author><name>Pipeline Lab</name></author>
          <entry>
            <yt:videoId>dQw4w9WgXcQ</yt:videoId>
            <title>Designing Native Desktop Media Players</title>
            <published>2026-12-20T12:00:00+00:00</published>
            <media:group>
              <media:thumbnail url="https://img.example/thumb.jpg" />
              <media:community><media:statistics views="42000" /></media:community>
            </media:group>
          </entry>
        </feed>"#;
    let feed_items =
        parse_atom_feed(&ch_id, "Fallback", FeedKind::Videos, atom_xml).expect("parse atom");
    assert_eq!(feed_items.len(), 1);
    assert_eq!(feed_items[0].video.id.as_str(), "dQw4w9WgXcQ");
    assert_eq!(feed_items[0].video.view_count, Some(42_000));

    let ytdlp_json = r#"{
        "id": "dQw4w9WgXcQ",
        "title": "Designing Native Desktop Media Players",
        "description": "0:00 Intro\n02:00 Rendering\n05:30 Audio",
        "channel_id": "UC_pipeline_01",
        "channel": "Pipeline Lab",
        "duration": 600.0,
        "formats": [
            {
                "url": "https://cdn.example/1080.mp4",
                "ext": "mp4",
                "vcodec": "avc1",
                "acodec": "mp4a",
                "height": 1080,
                "fps": 60.0,
                "tbr": 4200.0,
                "http_headers": { "User-Agent": "EcclesiaSidecar/1.0" }
            }
        ]
    }"#;
    let vid = feed_items[0].video.id.clone();
    let (details, manifest) = parse_ytdlp_video_json(ytdlp_json, &vid).expect("parse ytdlp");
    assert_eq!(manifest.video_streams.len(), 1);
    assert_eq!(
        manifest.stream_user_agent.as_deref(),
        Some("EcclesiaSidecar/1.0")
    );

    let next_json = r#"{
        "responseContext": { "visitorData": "VD_E2E_123" },
        "engagementPanels": [{
            "engagementPanelSectionListRenderer": {
                "targetId": "engagement-panel-comments-section",
                "header": {
                    "engagementPanelTitleHeaderRenderer": {
                        "menu": {
                            "sortFilterSubMenuRenderer": {
                                "subMenuItems": [{
                                    "serviceEndpoint": {
                                        "continuationCommand": { "token": "TOK_COMMENTS_E2E" }
                                    }
                                }]
                            }
                        }
                    }
                }
            }
        }]
    }"#;
    let extracted_tok =
        extract_comment_continuation_token(next_json).expect("extract comment token");
    assert_eq!(
        extracted_tok,
        Some(("TOK_COMMENTS_E2E".to_owned(), Some("VD_E2E_123".to_owned())))
    );

    let comments_json = r#"{
        "onResponseReceivedEndpoints": [{
            "reloadContinuationItemsCommand": {
                "continuationItems": [{
                    "commentThreadRenderer": {
                        "renderingPriority": "RENDERING_PRIORITY_PINNED_COMMENT",
                        "commentViewModel": {
                            "commentViewModel": {
                                "commentId": "UgxE2E01",
                                "commentKey": "ck1",
                                "toolbarStateKey": "tk1"
                            }
                        }
                    }
                }]
            }
        }],
        "frameworkUpdates": {
            "entityBatchUpdate": {
                "mutations": [
                    {
                        "entityKey": "ck1",
                        "payload": {
                            "commentEntityPayload": {
                                "properties": {
                                    "commentId": "UgxE2E01",
                                    "content": { "content": "Direct2D native playback uses 4x less RAM!" },
                                    "publishedTime": "1 day ago"
                                },
                                "author": {
                                    "displayName": "@PipelineReviewer",
                                    "channelId": "UC_reviewer_01",
                                    "avatarThumbnailUrl": "//img.example/avatar.jpg"
                                },
                                "toolbar": {
                                    "likeCountNotliked": "1.2K",
                                    "replyCount": "14"
                                }
                            }
                        }
                    },
                    {
                        "entityKey": "tk1",
                        "payload": {
                            "engagementToolbarStateEntityPayload": {
                                "heartState": "TOOLBAR_HEART_STATE_HEARTED"
                            }
                        }
                    }
                ]
            }
        }
    }"#;
    let (parsed_comments, _) =
        parse_innertube_comments_json(comments_json).expect("parse comments");
    assert_eq!(parsed_comments.len(), 1);
    assert_eq!(parsed_comments[0].author, "@PipelineReviewer");
    assert!(parsed_comments[0].is_pinned);
    assert!(parsed_comments[0].is_hearted);
    assert_eq!(parsed_comments[0].like_count, 1_200);
    assert_eq!(parsed_comments[0].reply_count, 14);
    assert_eq!(
        parsed_comments[0].author_avatar_url.as_deref(),
        Some("https://img.example/avatar.jpg")
    );

    // 2. Enrichment: k-anon hash prefix, SponsorBlock tracker, DeArrow toggle, chapters, storyboard, transcript.
    assert_eq!(video_hash_prefix(&vid).len(), 4);
    let resolved_ch = resolve_chapters(
        &details.chapters,
        &details.description,
        &[SponsorChapterSegment {
            uuid: "sb-ch-1".to_owned(),
            title: "Fallback".to_owned(),
            start_secs: 0.0,
            end_secs: 60.0,
            votes: 2,
        }],
    );
    assert_eq!(resolved_ch.source, ChapterSourceKind::DescriptionTimestamps);
    assert_eq!(resolved_ch.chapters.len(), 3);
    assert_eq!(active_chapter_index(&resolved_ch.chapters, 150), Some(1));

    let enrich_cfg = EnrichmentSettings {
        sponsor_rules: vec![SponsorCategoryRule {
            category: SponsorCategory::Sponsor,
            action: SponsorAction::AutoSkip,
            color_hex: None,
        }],
        ..Default::default()
    };
    let mut tracker = SponsorPlaybackTracker::from_settings(
        &enrich_cfg,
        vec![SponsorSegment {
            uuid: "seg-1".to_owned(),
            category: SponsorCategory::Sponsor,
            start_secs: 30.0,
            end_secs: 60.0,
            votes: 12,
        }],
    );
    assert!(matches!(
        tracker.evaluate(35.0, Some(&ch_id)),
        SponsorDecision::AutoSkip { target_secs, .. } if (target_secs - 60.0).abs() < 1e-6
    ));
    assert!(tracker.unskip_last().is_some());

    let mut branding = ResolvedVideoBranding::new(
        vid.clone(),
        details.summary.title.clone(),
        details.summary.thumbnail_url.clone(),
        Some(ecclesia_tube_core::DeArrowBranding {
            video_id: vid.clone(),
            title: Some("Native Desktop Media Player Design".to_owned()),
            thumbnail_url: Some("https://thumb.example/clean.jpg".to_owned()),
            original_title_preferred: false,
        }),
        DeArrowDisplayMode::UseCrowdsourced,
        DeArrowScope::TitlesAndThumbnails,
    );
    assert_eq!(
        branding.effective_title(),
        "Native Desktop Media Player Design"
    );
    branding.toggle_mode();
    assert_eq!(branding.effective_title(), details.summary.title);

    let sb_calc = StoryboardCalculator::new(StoryboardSpec {
        template_url: "https://img.example/M$M.jpg".to_owned(),
        frame_width: 160,
        frame_height: 90,
        cols: 5,
        rows: 5,
        interval_ms: 2_000,
    });
    let frame = sb_calc.frame_at(10.0).expect("storyboard frame");
    assert_eq!(frame.sheet_index, 0);

    let transcript = parse_transcript(
        "WEBVTT\n\n00:00:01.000 --> 00:00:04.500\nDirectComposition swap chains\n",
    )
    .expect("parse vtt");
    assert_eq!(transcript.active_cue_index(2.0), Some(0));
    assert_eq!(transcript.search("swap chains").len(), 1);

    // 3. Packs: compiled-in maintainer Ed25519 key is valid & non-empty.
    let maintainer_key = maintainer_verifying_key().expect("valid maintainer key");
    assert_eq!(maintainer_key.to_bytes(), MAINTAINER_ED25519_PUBLIC_KEY);
    assert_eq!(sha256_hex(b"ecclesia").len(), 64);

    // 4. Downloads: loopback HTTP progressive download completes cleanly.
    let temp = tempfile::tempdir().expect("tempdir");
    let body = b"ECCLESIA-TUBE-MEDIA-PAYLOAD-1234567890".to_vec();
    let body_srv = body.clone();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("addr");
    let srv = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req = [0u8; 2048];
        let _ = stream.read(&mut req);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_srv.len()
        );
        stream.write_all(resp.as_bytes()).expect("write hdr");
        stream.write_all(&body_srv).expect("write body");
        let _ = stream.flush();
    });

    let dl_mgr = DownloadManager::start(
        DownloadManagerConfig {
            max_concurrent: 1,
            packs_root: temp.path().join("packs"),
            binary_policy: BinarySearchPolicy::PackOnly,
            proxy_url: None,
        },
        ureq::Agent::new_with_defaults(),
    );
    let rx = dl_mgr.subscribe();
    let dl_id = DownloadId::try_new("dl-e2e-1").expect("dl id");
    dl_mgr
        .enqueue(DownloadRequest {
            id: dl_id,
            video_id: vid,
            title: "Pipeline Clip".to_owned(),
            kind: DownloadKind::VideoAndAudio,
            quality: MediaQuality::P1080,
            output_dir: temp.path().to_path_buf(),
            channel_name: Some("Pipeline Lab".to_owned()),
            stream_url: Some(format!("http://{addr}/clip.mp4")),
            audio_url: None,
            caption_url: None,
            thumbnail_url: None,
            filename_template: None,
        })
        .expect("enqueue download");

    let mut finished_path = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(DownloadEvent::Completed { record, .. }) =
            rx.recv_timeout(Duration::from_millis(150))
        {
            assert_eq!(record.status, DownloadStatus::Completed);
            finished_path = record.output_path;
            break;
        }
    }
    srv.join().expect("join server");
    dl_mgr.shutdown();

    let out_file = finished_path.expect("completed output path");
    assert_eq!(
        std::fs::read(Path::new(&out_file)).expect("read output"),
        body
    );
    let _packs = PackManager::new(temp.path().join("packs"));
}

#[test]
fn player_router_platform_icons_deep_links_and_power_work_together() {
    // Deep links across all supported route forms.
    let watch = parse_deep_link("ecclesiatube://watch/dQw4w9WgXcQ?t=1m30s").expect("watch link");
    assert_eq!(
        watch,
        DeepLinkTarget::Watch {
            video_id: VideoId::try_new("dQw4w9WgXcQ").expect("vid"),
            start_secs: Some(90),
        }
    );
    assert_eq!(
        parse_deep_link("https://www.youtube.com/@EccleSoftLabs/videos").expect("handle"),
        DeepLinkTarget::ChannelHandle("@EccleSoftLabs".to_owned())
    );
    assert_eq!(
        parse_deep_link("https://www.youtube.com/results?search_query=direct+composition")
            .expect("search"),
        DeepLinkTarget::Search("direct composition".to_owned())
    );

    // Pure-native PlayerRouter (Libmpv + External) & MpvRenderEngine SW BGRA frame helpers.
    let router = PlayerRouter::auto_select(PlayerEngineKind::External, MpvConfig::default());
    assert_eq!(router.active_engine(), PlayerEngineKind::External);
    let report = router.status_report();
    assert_eq!(report.preferred, PlayerEngineKind::External);

    assert_eq!(compute_sw_render_dimensions(3840, 2160), (1920, 1080));
    let png_bytes = encode_bgra_to_png(2, 1, &[255, 0, 0, 0, 0, 0, 255, 0]).expect("encode bgra");
    assert!(png_bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

    let engine = MpvRenderEngine::new_shared(
        Some(PathBuf::from("nonexistent-packs-dir")),
        Some(PathBuf::from("nonexistent-libmpv-e2e.dll")),
        None,
    );
    let waker_id = engine.register_frame_waker(Arc::new(|| {}));
    engine.unregister_frame_waker(waker_id);
    let _snap = engine.snapshot();
    engine.shutdown();

    // OS media metadata & SleepInhibitor RAII guard.
    let meta = OsMediaMetadata {
        title: "Zero-Airspace Video".to_owned(),
        artist: "Pipeline Lab".to_owned(),
        cover_url: None,
        duration_secs: Some(600),
    };
    assert_eq!(to_souvlaki_metadata(&meta).album, Some("Ecclesia Tube"));

    let inhibitor =
        SleepInhibitor::acquire(SleepInhibitKind::DisplayAndSystem).expect("inhibit sleep");
    assert!(inhibitor.is_active());
    inhibitor.set_active(false).expect("release via set_active");
    assert!(!inhibitor.is_active());

    // All 6 v4 app icons have distinct filenames and quiet active-icon tracking.
    let mut distinct_names = HashSet::new();
    for style in AppIconStyle::ALL {
        assert!(distinct_names.insert(distinct_user_icon_filename(style)));
        set_active_icon_quiet(style);
        assert_eq!(active_icon(), style);
    }
    assert_eq!(distinct_names.len(), ICON_VARIANT_COUNT);
    set_active_icon_quiet(AppIconStyle::AluminumSapphire);

    #[cfg(target_os = "windows")]
    {
        use ecclesia_tube_player_win::{
            CompositionSurfaceConfig, SurfaceMetrics, VIDEO_SURFACE_COMPONENT_NAME,
            VideoSurfaceHost,
        };
        assert_eq!(VIDEO_SURFACE_COMPONENT_NAME, "ecclesia.video-surface");
        let host = VideoSurfaceHost::new(
            CompositionSurfaceConfig::default(),
            SurfaceMetrics::from_logical_dips(1280.0, 720.0, 1.25),
        )
        .expect("construct VideoSurfaceHost");
        assert_eq!(host.metrics().width_px, 1600);
        assert_eq!(host.metrics().height_px, 900);
    }
}

#[test]
fn player_enhancement_suite_stream_proxy_codec_selection_and_transcript_work_end_to_end() {
    let player_settings = PlayerSettings {
        default_quality: MediaQuality::P1080,
        enhancements: PlayerEnhancementSettings {
            preferred_codec: VideoCodecPreference::Vp9,
            disable_high_framerate: true,
            loop_video_default: true,
            filters: VideoFilterPreset::WarmNight.to_settings(),
            transform: VideoTransformSettings {
                flip_horizontal: true,
                flip_vertical: false,
                rotation: VideoRotation::Deg90,
            },
            audio: AudioEnhancementSettings {
                boost_enabled: true,
                volume_boost: 3.5,
                bass_boost_db: 6.0,
                compressor_limiter: true,
            },
            ..PlayerEnhancementSettings::default()
        },
        ..PlayerSettings::default()
    };

    let vid = VideoId::try_new("enhTest0001").expect("valid video id");
    let manifest = StreamManifest {
        video_id: vid,
        video_streams: vec![
            VideoStream {
                url: "https://cdn.example/vp9-1080p60.webm".to_owned(),
                mime_type: "video/webm; codecs=\"vp09.00.41.08\"".to_owned(),
                height: 1080,
                fps: 60,
                bitrate_bps: 4_500_000,
                is_hdr: false,
                has_audio: false,
            },
            VideoStream {
                url: "https://cdn.example/vp9-1080p30.webm".to_owned(),
                mime_type: "video/webm; codecs=\"vp09.00.40.08\"".to_owned(),
                height: 1080,
                fps: 30,
                bitrate_bps: 2_600_000,
                is_hdr: false,
                has_audio: false,
            },
            VideoStream {
                url: "https://cdn.example/avc-720p30.mp4".to_owned(),
                mime_type: "video/mp4; codecs=\"avc1.64001F, mp4a.40.2\"".to_owned(),
                height: 720,
                fps: 30,
                bitrate_bps: 1_800_000,
                is_hdr: false,
                has_audio: true,
            },
        ],
        audio_streams: vec![AudioStream {
            url: "https://cdn.example/audio-en.m4a".to_owned(),
            mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".to_owned(),
            bitrate_bps: 128_000,
            language: Some("en-US".to_owned()),
            track_name: Some("English (Original)".to_owned()),
        }],
        hls_manifest_url: None,
        captions: Vec::new(),
        storyboard: None,
        expires_at_unix: None,
        stream_user_agent: Some("EcclesiaNativeUA/1.0".to_owned()),
    };

    let selected = select_best_video_stream(
        &manifest.video_streams,
        MediaQuality::P1080,
        VideoCodecPreference::Vp9,
        true,
    )
    .expect("select 30fps VP9 stream");
    assert_eq!(selected.url, "https://cdn.example/vp9-1080p30.webm");
    assert_eq!(selected.fps, 30);

    let chosen = select_media_streams_with_prefs(
        &manifest,
        player_settings.default_quality,
        StreamFormatMode::AdaptiveDash,
        Some("en"),
        player_settings.enhancements.preferred_codec,
        player_settings.enhancements.disable_high_framerate,
    )
    .expect("select adaptive pair");
    assert_eq!(chosen.primary_url, "https://cdn.example/vp9-1080p30.webm");
    assert_eq!(
        chosen.separate_audio_url,
        Some("https://cdn.example/audio-en.m4a")
    );

    // Pure-native libmpv audio & video filter chain synthesis.
    let af_chain = build_mpv_audio_filter_chain(&player_settings.enhancements.audio, true);
    assert!(af_chain.contains("lowshelf"));
    assert!(af_chain.contains("alimiter"));
    assert!(af_chain.contains("dynaudnorm"));
    let vf_chain = build_mpv_video_filter_chain(
        &player_settings.enhancements.filters,
        &player_settings.enhancements.transform,
    );
    assert!(vf_chain.contains("hflip"));
    const {
        assert!(DEFAULT_PROXY_CHUNK_BYTES >= DEFAULT_AUDIO_PROXY_CHUNK_BYTES);
    }

    // Real loopback StreamProxy translates open-ended `Range: bytes=0-` into bounded upstream
    // chunks carrying exact `StreamManifest.stream_user_agent`.
    let payload: Vec<u8> = (0..12_288_u32).map(|i| ((i * 31) % 251) as u8).collect();
    let origin_payload = Arc::new(payload.clone());
    let origin_listener = TcpListener::bind("127.0.0.1:0").expect("bind origin");
    let origin_addr = origin_listener.local_addr().expect("origin addr");
    let stop_origin = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop_origin);
    let origin_srv = thread::spawn(move || {
        for incoming in origin_listener.incoming() {
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            let Ok(mut conn) = incoming else { continue };
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            let Ok(cloned) = conn.try_clone() else {
                continue;
            };
            let mut reader = BufReader::new(cloned);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let mut range_val = None;
            loop {
                let mut hdr = String::new();
                if reader.read_line(&mut hdr).unwrap_or(0) == 0 {
                    break;
                }
                let t = hdr.trim();
                if t.is_empty() {
                    break;
                }
                if let Some((k, v)) = t.split_once(':')
                    && k.trim().eq_ignore_ascii_case("range")
                {
                    range_val = Some(v.trim().to_owned());
                }
            }
            let total = origin_payload.len() as u64;
            if let Some(rv) = range_val
                && let Some(bounds) = rv.strip_prefix("bytes=")
                && let Some((s_str, e_str)) = bounds.split_once('-')
                && let (Ok(s), Ok(e)) = (s_str.parse::<u64>(), e_str.parse::<u64>())
                && s <= e
                && s < total
            {
                let e = e.min(total - 1);
                let slice = &origin_payload[s as usize..=e as usize];
                let resp = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/mp4\r\nContent-Range: bytes {s}-{e}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    slice.len()
                );
                let _ = conn.write_all(resp.as_bytes());
                let _ = conn.write_all(slice);
            } else {
                let _ = conn.write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
            let _ = conn.flush();
        }
    });

    let proxy = StreamProxy::start_with_chunk_size(None, 4096).expect("start stream proxy");
    let local_url = proxy.register_stream(
        format!("http://{origin_addr}/videoplayback?clen=12288"),
        manifest.stream_user_agent.clone(),
        Some("audio/mp4; codecs=\"mp4a.40.2\"".to_owned()),
    );

    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build(),
    );
    let mut resp = agent
        .get(&local_url)
        .header("Range", "bytes=0-")
        .call()
        .expect("GET via stream proxy");
    assert_eq!(resp.status().as_u16(), 206);
    let mut got = Vec::new();
    resp.body_mut()
        .as_reader()
        .read_to_end(&mut got)
        .expect("read proxied body");
    assert_eq!(got, payload);

    // Session reset invalidates prior video stream token immediately.
    let _ = proxy.reset_session();
    let gone = agent.get(&local_url).call().expect("GET after reset");
    assert_eq!(gone.status().as_u16(), 404);
    proxy.shutdown();
    stop_origin.store(true, Ordering::Release);
    let _ = std::net::TcpStream::connect(origin_addr);
    origin_srv.join().expect("join origin server");

    // Loopback HTTP transcript fetch & VTT parse via EnrichmentHub.
    let vtt_body = "WEBVTT\n\n00:00:01.000 --> 00:00:04.500\nWelcome to local-first playback.\n";
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind transcript loopback");
    let addr = listener.local_addr().expect("loopback addr");
    let srv = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/vtt; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                vtt_body.len(),
                vtt_body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let hub = EnrichmentHub::new(EnrichmentSettings::default());
    let cues = hub
        .fetch_transcript_from_url(&format!("http://{addr}/caption.vtt"), None)
        .expect("fetch loopback vtt transcript");
    srv.join().expect("join transcript server");
    assert_eq!(cues.len(), 1);
    assert!(cues[0].text.contains("local-first playback"));
}
