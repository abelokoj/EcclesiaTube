//! Local-first SQLite WAL + FTS5 persistence, versioned migrations, parental Argon2id lock,
//! full library CRUD, and multi-format import/export for Ecclesia Tube.

pub mod import_export;
mod local_media_recap;
pub mod models;
pub mod parental;
mod repository;
mod schema;

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use thiserror::Error;

pub use import_export::{ExchangeFormat, ImportReport};
pub use models::{
    DuplicatePolicy, FolderScope, FolderTreeNode, FtsEntityKind, FtsSearchHit,
    QuickBookmarkOutcome, StoredChannelOverride, StoredTranscript, WatchedRemovalPolicy,
};
pub use parental::{
    ParentalLockPolicy, ParentalLockStatus, ParentalVerificationOutcome, hash_parental_passphrase,
    verify_parental_passphrase,
};
pub use schema::{
    ALL_CHANNELS_PROFILE_ID, FAVORITES_PLAYLIST_ID, LOCAL_MEDIA_PROFILE_ID, SCHEMA_VERSION,
    WATCH_LATER_PLAYLIST_ID,
};

/// Storage error returned by [`Store`] operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StoreError {
    /// Underlying SQLite database error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Settings TOML serialization or deserialization error.
    #[error("settings format error: {0}")]
    SettingsFormat(String),
    /// Password hashing or verification failure.
    #[error("passphrase hashing error: {0}")]
    PassphraseHash(String),
    /// Stored identifier failed domain validation.
    #[error("corrupt identifier in store: {0}")]
    InvalidIdentifier(#[from] ecclesia_tube_core::ValidationError),
    /// Requested entity was not found in the store.
    #[error("record not found: {0}")]
    NotFound(String),
    /// Attempted to delete or overwrite a built-in protected record.
    #[error("protected record cannot be removed: {0}")]
    ProtectedItem(String),
    /// Folder hierarchy edit would introduce a parent-child cycle.
    #[error("folder hierarchy cycle detected: {0}")]
    CycleDetected(String),
    /// Import or export format parsing/serialization failure.
    #[error("import/export error: {0}")]
    ImportExport(String),
    /// Filesystem or byte-stream I/O error during backup handling.
    #[error("store I/O error: {0}")]
    Io(String),
}

/// Embedded SQLite store backing all local Ecclesia Tube library data.
#[derive(Debug)]
pub struct Store {
    pub(crate) conn: Connection,
}

impl Store {
    /// Opens or creates the SQLite library database at `path`, enables WAL mode, and runs migrations.
    ///
    /// # Errors
    /// Returns [`StoreError`] if SQLite cannot open the path or apply schema migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        let store = Self { conn };
        schema::configure_and_migrate(&store.conn)?;
        Ok(store)
    }

    /// Opens an isolated in-memory SQLite database for deterministic unit and integration tests.
    ///
    /// # Errors
    /// Returns [`StoreError`] if SQLite initialization or migration fails.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        schema::configure_and_migrate(&store.conn)?;
        Ok(store)
    }

    /// Returns the applied schema version recorded in `schema_migrations`.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the query fails.
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        let version: Option<i64> = self
            .conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .optional()?
            .flatten();
        Ok(version.unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use ecclesia_tube_core::{
        AppIconStyle, AppSettings, ChannelFilterOverride, ChannelId, DownloadId, DownloadKind,
        DownloadRecord, DownloadStatus, FeedItem, FeedKind, FolderId, HistoryEntry, MediaQuality,
        PlaylistEntry, PlaylistId, PlaylistSummary, Profile, ProfileId, QueueInsertPosition,
        QueueLoopMode, QueueShuffleMode, Subscription, SubscriptionFolder, TranscriptCue, VideoId,
        VideoSummary, WatchQueue,
    };

    use super::*;

    fn sample_video(id: &str, title: &str, channel: &str, duration: Option<u64>) -> VideoSummary {
        VideoSummary {
            id: VideoId::try_new(id).expect("vid"),
            title: title.to_owned(),
            channel_id: ChannelId::try_new(channel).expect("cid"),
            channel_name: format!("Channel {channel}"),
            duration_secs: duration,
            view_count: Some(500),
            published_unix: Some(1_700_000_000),
            thumbnail_url: None,
            kind: FeedKind::Videos,
            is_live: false,
            is_upcoming: false,
        }
    }

    #[test]
    fn sqlite_wal_fts5_and_default_profile_initialize() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let db_path = dir.path().join("library.db");
        let store = Store::open(&db_path).expect("open sqlite store");

        assert_eq!(
            store.schema_version().expect("schema version"),
            SCHEMA_VERSION
        );

        let profiles = store.list_profiles().expect("list profiles");
        assert_eq!(profiles.len(), 2);
        assert!(profiles[0].is_all_channels);
        assert_eq!(profiles[1].id.as_str(), LOCAL_MEDIA_PROFILE_ID);
        assert!(profiles[1].is_local_media());
        assert!(
            store
                .delete_profile(&ProfileId::try_new(LOCAL_MEDIA_PROFILE_ID).expect("local id"))
                .is_err()
        );

        // Built-in protected playlists are seeded cleanly.
        let playlists = store.list_playlists().expect("list playlists");
        assert!(
            playlists
                .iter()
                .any(|p| p.id.as_str() == FAVORITES_PLAYLIST_ID)
        );
        assert!(
            playlists
                .iter()
                .any(|p| p.id.as_str() == WATCH_LATER_PLAYLIST_ID)
        );

        store
            .index_fts_entry(
                "transcript",
                "vid-1",
                "Rust Graphics",
                "DirectComposition zero airspace",
            )
            .expect("index fts");
        let hits = store
            .search_fts("DirectComposition", 10)
            .expect("search fts");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, "vid-1");
    }

    #[test]
    fn parental_passphrase_uses_argon2id_roundtrip() {
        let phc = hash_parental_passphrase("correct-horse-battery").expect("hash passphrase");
        assert!(phc.starts_with("$argon2id$"));
        assert!(verify_parental_passphrase("correct-horse-battery", &phc).expect("verify ok"));
        assert!(!verify_parental_passphrase("wrong-passphrase", &phc).expect("verify wrong"));
    }

    #[test]
    fn profiles_nested_folders_multi_membership_and_channel_overrides() {
        let store = Store::open_in_memory().expect("open");
        let all_id = ProfileId::try_new(ALL_CHANNELS_PROFILE_ID).expect("all");
        let study_id = ProfileId::try_new("study").expect("study");

        store
            .create_profile(&Profile {
                id: study_id.clone(),
                name: "Study".to_owned(),
                badge_color_hex: "#10B981".to_owned(),
                is_all_channels: false,
                kind: ecclesia_tube_core::WorkspaceKind::Online,
                created_at_unix: 100,
            })
            .expect("create study");
        assert!(store.delete_profile(&all_id).is_err());

        let f_root = FolderId::try_new("f-systems").expect("f1");
        let f_child = FolderId::try_new("f-rust").expect("f2");
        let f_alt = FolderId::try_new("f-graphics").expect("f3");

        store
            .create_folder(&SubscriptionFolder {
                id: f_root.clone(),
                profile_id: study_id.clone(),
                parent_id: None,
                name: "Systems".to_owned(),
                sort_order: 1,
            })
            .expect("root folder");
        store
            .create_folder(&SubscriptionFolder {
                id: f_child.clone(),
                profile_id: study_id.clone(),
                parent_id: Some(f_root.clone()),
                name: "Rust".to_owned(),
                sort_order: 1,
            })
            .expect("child folder");
        store
            .create_folder(&SubscriptionFolder {
                id: f_alt.clone(),
                profile_id: study_id.clone(),
                parent_id: None,
                name: "Graphics".to_owned(),
                sort_order: 2,
            })
            .expect("alt folder");

        // Cycle prevention: root cannot become child of its descendant.
        let cycle_err = store.update_folder(&SubscriptionFolder {
            id: f_root.clone(),
            profile_id: study_id.clone(),
            parent_id: Some(f_child.clone()),
            name: "Systems".to_owned(),
            sort_order: 1,
        });
        assert!(matches!(cycle_err, Err(StoreError::CycleDetected(_))));

        let cid = ChannelId::try_new("UC_rust_lab").expect("cid");
        store
            .upsert_subscription(
                &study_id,
                &Subscription {
                    channel_id: cid.clone(),
                    channel_name: "Rust Systems Lab".to_owned(),
                    avatar_url: None,
                    subscriber_count: Some(41_500),
                    folder_id: Some(f_child.clone()),
                    rss_etag: Some("\"etag-1\"".to_owned()),
                    subscribed_at_unix: 200,
                },
            )
            .expect("subscribe");
        // Multi-folder membership!
        store
            .assign_channel_to_folder(&study_id, &cid, &f_alt)
            .expect("multi-folder");

        assert!(
            store
                .is_subscribed(&all_id, &cid)
                .expect("superset cascade")
        );
        assert_eq!(
            store
                .list_channel_folders(&study_id, &cid)
                .expect("folders")
                .len(),
            2
        );
        assert_eq!(
            store
                .list_channels_in_folder(&study_id, &f_root, FolderScope::DirectOnly)
                .expect("direct")
                .len(),
            0
        );
        assert_eq!(
            store
                .list_channels_in_folder(&study_id, &f_root, FolderScope::IncludeDescendants)
                .expect("recursive")
                .len(),
            1
        );

        let tree = store.list_folder_tree(&study_id).expect("tree");
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].children.len(), 1);

        // Per-channel overrides + RSS validators.
        store
            .set_channel_override(&StoredChannelOverride {
                filter: ChannelFilterOverride {
                    channel_id: cid.clone(),
                    playback_rate: Some(1.75),
                    exclude_sponsorblock: true,
                    hide_shorts: Some(true),
                    hide_live: Some(false),
                    bypass_title_filters: true,
                    bypass_duration_filters: false,
                },
                rss_etag: Some("\"etag-2\"".to_owned()),
                rss_last_modified: Some("Wed, 23 Dec 2026 10:00:00 GMT".to_owned()),
                updated_at_unix: 300,
            })
            .expect("save override");
        let loaded_ov = store
            .get_channel_override(&cid)
            .expect("load ov")
            .expect("present");
        assert_eq!(loaded_ov.filter.playback_rate, Some(1.75));
        assert!(loaded_ov.filter.exclude_sponsorblock);
        assert_eq!(loaded_ov.rss_etag.as_deref(), Some("\"etag-2\""));
    }

    #[test]
    fn playlists_watch_queue_history_transcripts_downloads_and_fts_work() {
        let store = Store::open_in_memory().expect("open");
        let pl_id = PlaylistId::try_new("pl-rust").expect("pl");
        let fav_id = PlaylistId::try_new(FAVORITES_PLAYLIST_ID).expect("fav");

        // Protected playlist cannot be deleted.
        assert!(matches!(
            store.delete_playlist(&fav_id),
            Err(StoreError::ProtectedItem(_))
        ));

        store
            .create_playlist(&PlaylistSummary {
                id: pl_id.clone(),
                title: "Rust Talks".to_owned(),
                description: "Systems talks".to_owned(),
                item_count: 0,
                thumbnail_url: None,
                is_local: true,
                is_protected: false,
                updated_at_unix: 100,
            })
            .expect("create playlist");

        let v1 = sample_video("vid001", "Ownership Deep Dive", "UC_a", Some(600));
        let v2 = sample_video("vid002", "Zero-Copy Parsers", "UC_b", Some(1200));

        assert!(
            store
                .add_playlist_item(
                    &pl_id,
                    &PlaylistEntry {
                        entry_id: "e1".to_owned(),
                        video: v1.clone(),
                        position: 0,
                        added_at_unix: 101,
                    },
                    DuplicatePolicy::SkipIfPresent,
                )
                .expect("add e1")
        );
        // Duplicate skipped when SkipIfPresent.
        assert!(
            !store
                .add_playlist_item(
                    &pl_id,
                    &PlaylistEntry {
                        entry_id: "e1-dup-skip".to_owned(),
                        video: v1.clone(),
                        position: 1,
                        added_at_unix: 102,
                    },
                    DuplicatePolicy::SkipIfPresent,
                )
                .expect("skip dup")
        );
        // Duplicate allowed explicitly, then cleaned by deduplicate_playlist.
        assert!(
            store
                .add_playlist_item(
                    &pl_id,
                    &PlaylistEntry {
                        entry_id: "e1-dup".to_owned(),
                        video: v1.clone(),
                        position: 1,
                        added_at_unix: 103,
                    },
                    DuplicatePolicy::AllowDuplicate,
                )
                .expect("allow dup")
        );
        assert!(
            store
                .add_playlist_item(
                    &pl_id,
                    &PlaylistEntry {
                        entry_id: "e2".to_owned(),
                        video: v2.clone(),
                        position: 2,
                        added_at_unix: 104,
                    },
                    DuplicatePolicy::SkipIfPresent,
                )
                .expect("add e2")
        );
        assert_eq!(store.deduplicate_playlist(&pl_id, 110).expect("dedup"), 1);
        store
            .reorder_playlist_item(&pl_id, 1, 0, 115)
            .expect("reorder");
        let ordered = store.list_playlist_items(&pl_id).expect("list");
        assert_eq!(ordered[0].video.id.as_str(), "vid002");

        // Quick bookmark toggles cleanly.
        assert_eq!(
            store
                .quick_bookmark_video(&v1, &fav_id, 120)
                .expect("qb add"),
            QuickBookmarkOutcome::Added
        );
        assert_eq!(
            store
                .quick_bookmark_video(&v1, &fav_id, 121)
                .expect("qb remove"),
            QuickBookmarkOutcome::Removed
        );

        // Watch Queue persistence.
        let mut queue = WatchQueue::new();
        queue.enqueue(
            v1.clone(),
            QueueInsertPosition::AppendLast,
            Some("Subs".to_owned()),
            200,
        );
        queue.enqueue(v2.clone(), QueueInsertPosition::AppendLast, None, 201);
        queue.jump_to(1);
        queue.set_loop_mode(QueueLoopMode::RepeatAll);
        queue.set_shuffle(QueueShuffleMode::Linear, 0);
        store.save_watch_queue(&queue, 205).expect("save queue");
        let restored_q = store.load_watch_queue().expect("load queue");
        assert_eq!(restored_q.len(), 2);
        assert_eq!(restored_q.current_index(), Some(1));
        assert_eq!(restored_q.loop_mode(), QueueLoopMode::RepeatAll);

        // Watch history, resume threshold, hide-watched, auto-prune.
        store
            .record_watch_history(&HistoryEntry {
                video: v1.clone(),
                progress_secs: 560, // 93.3% of 600s -> watched
                watched_at_unix: 1_000,
                last_playlist_id: Some(pl_id.clone()),
            })
            .expect("hist v1");
        store
            .record_watch_history(&HistoryEntry {
                video: v2.clone(),
                progress_secs: 180, // 15% of 1200s -> resumable, not fully watched
                watched_at_unix: 2_000,
                last_playlist_id: None,
            })
            .expect("hist v2");
        assert_eq!(
            store.resume_position_secs(&v2.id, 5, 10).expect("resume"),
            Some(180)
        );
        assert!(store.is_video_watched(&v1.id, 90).expect("v1 watched"));
        assert!(!store.is_video_watched(&v2.id, 90).expect("v2 partial"));

        let removed_watched = store
            .remove_watched_from_playlist(
                &pl_id,
                WatchedRemovalPolicy::FullyWatchedOnly {
                    completion_percent: 90,
                },
                2_100,
            )
            .expect("remove watched");
        assert_eq!(removed_watched, 1);

        // Search history + Feed cache + Transcripts + Downloads + Scoped FTS5.
        store
            .record_search_query("rust graphics", 3_000)
            .expect("sh");
        store.record_search_query("rust async", 3_010).expect("sh2");
        assert_eq!(
            store
                .list_search_history(Some("rust "), 10)
                .expect("list sh")
                .len(),
            2
        );

        let feed_item = FeedItem {
            video: v2.clone(),
            feed_kind: FeedKind::Videos,
        };
        store
            .upsert_feed_cache(&v2.channel_id, FeedKind::Videos, &[feed_item], 3_100)
            .expect("cache feed");
        let cached = store
            .list_cached_feed(
                std::slice::from_ref(&v2.channel_id),
                FeedKind::Videos,
                10,
                0,
            )
            .expect("list cached");
        assert_eq!(cached.len(), 1);

        store
            .save_transcript(
                &v2.id,
                "en",
                &v2.title,
                &[TranscriptCue {
                    start_secs: 12.5,
                    duration_secs: 4.0,
                    text: "Deterministic parser combinators avoid allocations".to_owned(),
                }],
                3_200,
            )
            .expect("save transcript");
        let loaded_tx = store
            .load_transcript(&v2.id)
            .expect("load tx")
            .expect("exists");
        assert_eq!(loaded_tx.cues.len(), 1);

        let hits = store
            .search_fts_scoped("combinators", &[FtsEntityKind::Transcript], 10)
            .expect("fts scoped");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].entity_id, "vid002");

        let dl_id = DownloadId::try_new("dl-1").expect("dl");
        store
            .upsert_download(
                &DownloadRecord {
                    id: dl_id.clone(),
                    video_id: v2.id.clone(),
                    title: v2.title.clone(),
                    kind: DownloadKind::VideoAndAudio,
                    quality: MediaQuality::P1080,
                    status: DownloadStatus::Completed,
                    bytes_downloaded: 1024,
                    total_bytes: Some(1024),
                    output_path: Some("video.mkv".to_owned()),
                    error_message: None,
                },
                3_300,
            )
            .expect("upsert dl");
        assert_eq!(
            store
                .list_downloads(Some(DownloadStatus::Completed))
                .expect("list dl")
                .len(),
            1
        );

        assert_eq!(store.prune_history_older_than(1_500).expect("prune"), 1);
        assert!(store.get_history_entry(&v1.id).expect("pruned").is_none());
    }

    #[test]
    fn import_export_all_formats_round_trip_and_full_backup_redacts_parental_secret() {
        let src = Store::open_in_memory().expect("src");
        let all_id = ProfileId::try_new(ALL_CHANNELS_PROFILE_ID).expect("all");
        let folder_id = FolderId::try_new("f-tech").expect("f");

        src.create_folder(&SubscriptionFolder {
            id: folder_id.clone(),
            profile_id: all_id.clone(),
            parent_id: None,
            name: "Engineering".to_owned(),
            sort_order: 1,
        })
        .expect("folder");
        src.upsert_subscription(
            &all_id,
            &Subscription {
                channel_id: ChannelId::try_new("UC_eng_001").expect("cid"),
                channel_name: "Engineering, Systems & More".to_owned(),
                avatar_url: None,
                subscriber_count: Some(14_300),
                folder_id: Some(folder_id),
                rss_etag: None,
                subscribed_at_unix: 100,
            },
        )
        .expect("sub");

        let pl_id = PlaylistId::try_new("pl-export").expect("pl");
        src.create_playlist(&PlaylistSummary {
            id: pl_id.clone(),
            title: "Benchmarks".to_owned(),
            description: "Perf runs".to_owned(),
            item_count: 0,
            thumbnail_url: None,
            is_local: true,
            is_protected: false,
            updated_at_unix: 150,
        })
        .expect("pl");
        let v = sample_video("vid999", "SIMD Intro", "UC_eng_001", Some(420));
        src.add_playlist_item(
            &pl_id,
            &PlaylistEntry {
                entry_id: "pe-1".to_owned(),
                video: v.clone(),
                position: 0,
                added_at_unix: 155,
            },
            DuplicatePolicy::SkipIfPresent,
        )
        .expect("pl item");
        src.record_watch_history(&HistoryEntry {
            video: v,
            progress_secs: 120,
            watched_at_unix: 200,
            last_playlist_id: Some(pl_id),
        })
        .expect("hist");

        // Configure parental passphrase + custom setting before exporting full backup!
        src.set_parental_passphrase("ultra-secret-parental-pass", 250)
            .expect("set parental");
        let mut settings = AppSettings::default();
        settings.appearance.app_icon = AppIconStyle::SatinGoldOnyx;
        settings.parental.family_friendly_only = true;
        src.save_settings(&settings).expect("save settings");

        // Round-trip every subscription exchange format.
        for format in [
            ExchangeFormat::PortableJson,
            ExchangeFormat::NdjsonDb,
            ExchangeFormat::Opml,
            ExchangeFormat::TakeoutCsv,
            ExchangeFormat::TakeoutJson,
        ] {
            let exported = src
                .export_subscriptions(&all_id, format)
                .expect("export subs");
            let dst = Store::open_in_memory().expect("dst");
            let report = dst
                .import_subscriptions(&all_id, format, &exported, 500)
                .expect("import subs");
            assert_eq!(report.subscriptions_imported, 1, "format {format:?}");
            assert_eq!(dst.list_subscriptions(&all_id).expect("list").len(), 1);
        }

        // Round-trip playlists across NDJSON, CSV, JSON.
        for format in [
            ExchangeFormat::PortableJson,
            ExchangeFormat::NdjsonDb,
            ExchangeFormat::TakeoutCsv,
            ExchangeFormat::TakeoutJson,
        ] {
            let exported = src.export_playlists(format).expect("export pl");
            let dst = Store::open_in_memory().expect("dst");
            let report = dst
                .import_playlists(format, &exported, 500)
                .expect("import pl");
            assert!(report.playlist_items_imported >= 1, "format {format:?}");
        }

        // Round-trip history across PortableJson, NdjsonDb, TakeoutJson.
        for format in [
            ExchangeFormat::PortableJson,
            ExchangeFormat::NdjsonDb,
            ExchangeFormat::TakeoutJson,
        ] {
            let exported = src.export_history(format).expect("export hist");
            let dst = Store::open_in_memory().expect("dst");
            let report = dst
                .import_history(format, &exported, 500)
                .expect("import hist");
            assert_eq!(report.history_imported, 1, "format {format:?}");
        }

        // Full single-file archive backup: restores everything AND leaks ZERO parental secrets!
        let backup_bytes = src.export_full_backup_bytes(999).expect("full backup");
        let raw_lossy = String::from_utf8_lossy(&backup_bytes);
        assert!(!raw_lossy.contains("ultra-secret-parental-pass"));
        assert!(!raw_lossy.contains("argon2id"));

        let restored = Store::open_in_memory().expect("restored store");
        let report = restored
            .import_full_backup_bytes(&backup_bytes)
            .expect("restore backup");
        assert!(report.settings_imported);
        assert_eq!(report.subscriptions_imported, 1);
        assert_eq!(report.history_imported, 1);
        assert!(
            !restored
                .has_parental_passphrase()
                .expect("no parental leaked")
        );
        let loaded_settings = restored.load_settings().expect("settings");
        assert_eq!(
            loaded_settings.appearance.app_icon,
            AppIconStyle::SatinGoldOnyx
        );
        assert!(loaded_settings.parental.family_friendly_only);
    }

    #[test]
    fn store_persists_player_enhancement_settings_cleanly() {
        let store = Store::open_in_memory().expect("open");
        let mut settings = AppSettings::default();
        settings.player.enhancements.audio.boost_enabled = true;
        settings.player.enhancements.audio.volume_boost = 3.25;
        settings.player.enhancements.cinema.enabled = true;
        settings.player.enhancements.transform.flip_horizontal = true;
        settings.player.enhancements.filters =
            ecclesia_tube_core::VideoFilterPreset::WarmNight.to_settings();
        store.save_settings(&settings).expect("save settings");

        let reloaded = store.load_settings().expect("load settings");
        assert_eq!(reloaded.player.enhancements, settings.player.enhancements);
    }

    #[test]
    fn store_migrates_legacy_composited_shaka_setting_to_libmpv() {
        let store = Store::open_in_memory().expect("open");
        store
            .conn
            .execute(
                "INSERT OR REPLACE INTO kv_settings (key, value_toml) VALUES ('app_settings', ?1)",
                rusqlite::params!["[player]\nengine = \"composited-shaka\"\n"],
            )
            .expect("seed legacy engine");
        let loaded = store.load_settings().expect("load migrated settings");
        assert_eq!(
            loaded.player.engine,
            ecclesia_tube_core::PlayerEngineKind::Libmpv
        );

        // Verify StreamManifest JSON without stream_user_agent still deserializes cleanly.
        let legacy_manifest_json = r#"{
            "video_id": "dQw4w9WgXcQ",
            "video_streams": [],
            "audio_streams": [],
            "hls_manifest_url": null,
            "captions": [],
            "storyboard": null,
            "expires_at_unix": null
        }"#;
        let parsed: ecclesia_tube_core::StreamManifest =
            serde_json::from_str(legacy_manifest_json).expect("legacy manifest parses");
        assert!(parsed.stream_user_agent.is_none());
    }

    #[test]
    fn sqlite_wal_performance_pragmas_and_batched_feed_cache_are_active() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("perf.db");
        let store = Store::open(&db_path).expect("open perf db");

        let journal_mode: String = store
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .expect("journal_mode");
        let temp_store: i64 = store
            .conn
            .pragma_query_value(None, "temp_store", |r| r.get(0))
            .expect("temp_store");
        let cache_size: i64 = store
            .conn
            .pragma_query_value(None, "cache_size", |r| r.get(0))
            .expect("cache_size");
        let journal_limit: i64 = store
            .conn
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .expect("journal_size_limit");

        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        assert_eq!(temp_store, 2, "temp_store must be MEMORY (2)");
        assert_eq!(cache_size, -16_000, "cache_size must be -16000 KiB");
        assert_eq!(
            journal_limit, 16_777_216,
            "journal_size_limit must be 16 MiB"
        );

        // Verify batched feed upsert + prepared statement reuse.
        let cid = ChannelId::try_new("UC_perf_batch").expect("cid");
        let batch: Vec<FeedItem> = (0..25)
            .map(|i| FeedItem {
                video: sample_video(
                    &format!("perfVid{i:02}"),
                    &format!("Video {i}"),
                    "UC_perf_batch",
                    Some(300),
                ),
                feed_kind: FeedKind::Videos,
            })
            .collect();
        assert_eq!(
            store
                .upsert_feed_cache(&cid, FeedKind::Videos, &batch, 5_000)
                .expect("batched feed upsert"),
            25
        );
        let loaded = store
            .list_cached_feed(std::slice::from_ref(&cid), FeedKind::Videos, 25, 0)
            .expect("list cached");
        assert_eq!(loaded.len(), 25);

        // Re-opening warm DB hits fast-path schema version check cleanly.
        drop(store);
        let warm = Store::open(&db_path).expect("reopen warm db");
        assert_eq!(warm.schema_version().expect("version"), SCHEMA_VERSION);
        // Schema v4 seeds both built-in workspaces: All Channels + Local Media.
        assert_eq!(warm.list_profiles().expect("profiles").len(), 2);
    }

    #[test]
    fn schema_v3_study_notes_saved_searches_fts_and_v2_upgrade_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("upgrade_v2_v3.db");
        let store = Store::open(&db_path).expect("open latest schema");
        assert_eq!(store.schema_version().expect("latest"), SCHEMA_VERSION);

        // Simulate a v2 database and verify re-opening cleanly migrates v2 -> v3 -> v4.
        store
            .conn
            .execute_batch(
                "DROP TABLE study_notes;
                 DROP TABLE saved_searches;
                 DROP TABLE local_media_folders;
                 DROP TABLE local_media_items;
                 DROP TABLE playback_sessions;
                 DELETE FROM schema_migrations WHERE version >= 3;",
            )
            .expect("simulate v2");
        assert_eq!(store.schema_version().expect("v2"), 2);
        drop(store);

        let migrated = Store::open(&db_path).expect("migrate v2 to latest");
        assert_eq!(
            migrated.schema_version().expect("migrated latest"),
            SCHEMA_VERSION
        );

        // Study notes CRUD + FTS5 indexing + Markdown export.
        let v1 = VideoId::try_new("studyVid001").expect("vid");
        let n1 = ecclesia_tube_core::StudyNoteRecord {
            id: "note-1".to_owned(),
            video_id: v1.clone(),
            video_title: "Borrow Checker Architecture".to_owned(),
            timestamp_secs: 125,
            body: "Polonius tracks loan origins across control-flow graphs.".to_owned(),
            created_at_unix: 1_000,
            updated_at_unix: 1_000,
        };
        let n2 = ecclesia_tube_core::StudyNoteRecord {
            id: "note-2".to_owned(),
            video_id: v1.clone(),
            video_title: "Borrow Checker Architecture".to_owned(),
            timestamp_secs: 3_665,
            body: "Two-phase borrows relax method receiver conflicts.".to_owned(),
            created_at_unix: 1_010,
            updated_at_unix: 1_010,
        };
        migrated.upsert_study_note(&n2).expect("upsert n2");
        migrated.upsert_study_note(&n1).expect("upsert n1");

        let by_video = migrated.list_study_notes(Some(&v1)).expect("list notes");
        assert_eq!(by_video.len(), 2);
        assert_eq!(by_video[0].id, "note-1");
        assert_eq!(by_video[1].id, "note-2");
        assert_eq!(
            migrated
                .get_study_note("note-1")
                .expect("get")
                .expect("present")
                .timestamp_secs,
            125
        );

        let fts_hits = migrated
            .search_fts_scoped("Polonius", &[FtsEntityKind::StudyNote], 10)
            .expect("fts note");
        assert_eq!(fts_hits.len(), 1);
        assert_eq!(fts_hits[0].entity_id, "note-1");

        let md = migrated
            .export_study_notes_markdown(Some(&v1))
            .expect("export md");
        assert!(md.contains("## Borrow Checker Architecture (`studyVid001`)"));
        assert!(md.contains("**[02:05](https://www.youtube.com/watch?v=studyVid001&t=125s)**"));
        assert!(md.contains("**[01:01:05](https://www.youtube.com/watch?v=studyVid001&t=3665s)**"));

        assert!(migrated.delete_study_note("note-2").expect("delete note"));
        assert_eq!(
            migrated
                .list_study_notes(Some(&v1))
                .expect("after del")
                .len(),
            1
        );

        // Saved searches CRUD preserving structured filters.
        let saved = ecclesia_tube_core::SavedSearch {
            id: "ss-1".to_owned(),
            label: "HD Rust Lectures".to_owned(),
            query: "rust compilers".to_owned(),
            filters: ecclesia_tube_core::SearchFilters {
                kind: ecclesia_tube_core::SearchTypeFilter::Video,
                duration: ecclesia_tube_core::SearchDurationFilter::Long,
                date: ecclesia_tube_core::SearchDateFilter::ThisYear,
                sort: ecclesia_tube_core::SearchSortOrder::UploadDate,
                features: vec![ecclesia_tube_core::SearchFeatureFilter::Hd],
                family_safe_only: true,
            },
            created_at_unix: 2_000,
        };
        migrated.save_search(&saved).expect("save search");
        let loaded_saved = migrated
            .get_saved_search("ss-1")
            .expect("get saved")
            .expect("exists");
        assert_eq!(loaded_saved, saved);
        assert_eq!(migrated.list_saved_searches().expect("list saved").len(), 1);
        assert!(migrated.delete_saved_search("ss-1").expect("del saved"));
        assert!(
            migrated
                .list_saved_searches()
                .expect("empty saved")
                .is_empty()
        );
    }

    #[test]
    fn watch_history_stats_computes_totals_completion_and_top_channels() {
        let store = Store::open_in_memory().expect("open");
        let v1 = sample_video("statV1", "Part 1", "UC_alpha", Some(1000));
        let v2 = sample_video("statV2", "Part 2", "UC_alpha", Some(1000));
        let v3 = sample_video("statV3", "Other", "UC_beta", Some(500));

        store
            .record_watch_history(&HistoryEntry {
                video: v1,
                progress_secs: 950, // 95% -> completed
                watched_at_unix: 100,
                last_playlist_id: None,
            })
            .expect("h1");
        store
            .record_watch_history(&HistoryEntry {
                video: v2,
                progress_secs: 400, // 40% -> partial
                watched_at_unix: 200,
                last_playlist_id: None,
            })
            .expect("h2");
        store
            .record_watch_history(&HistoryEntry {
                video: v3,
                progress_secs: 500, // 100% -> completed
                watched_at_unix: 300,
                last_playlist_id: None,
            })
            .expect("h3");

        let stats = store.watch_history_stats().expect("stats");
        assert_eq!(stats.total_videos, 3);
        assert_eq!(stats.completed_videos, 2);
        assert_eq!(stats.total_watch_secs, 1850);
        assert_eq!(stats.total_duration_secs, 2500);
        assert_eq!(stats.top_channels.len(), 2);
        assert_eq!(stats.top_channels[0].channel_id.as_str(), "UC_alpha");
        assert_eq!(stats.top_channels[0].videos_watched, 2);
        assert_eq!(stats.top_channels[0].total_watch_secs, 1350);
        assert_eq!(stats.top_channels[1].channel_id.as_str(), "UC_beta");
        assert_eq!(stats.top_channels[1].total_watch_secs, 500);
    }

    #[test]
    fn mobile_subscriptions_json_playlist_url_list_search_history_and_v3_backup_round_trip() {
        let src = Store::open_in_memory().expect("src");
        let all_id = ProfileId::try_new(ALL_CHANNELS_PROFILE_ID).expect("all");

        // MobileSubscriptionsJson round-trip (also accepts minimal payload without app_version).
        let minimal_mobile = r#"{
            "subscriptions": [
                {"url": "https://www.youtube.com/channel/UC_mobile_01", "name": "Mobile Channel One"},
                {"url": "https://example.invalid/not-a-channel", "name": "Skipped"}
            ]
        }"#;
        let rep = src
            .import_subscriptions(
                &all_id,
                ExchangeFormat::MobileSubscriptionsJson,
                minimal_mobile,
                100,
            )
            .expect("import mobile");
        assert_eq!(rep.subscriptions_imported, 1);
        assert_eq!(rep.skipped_records, 1);

        let exported_mobile = src
            .export_subscriptions(&all_id, ExchangeFormat::MobileSubscriptionsJson)
            .expect("export mobile");
        assert!(exported_mobile.contains("https://www.youtube.com/channel/UC_mobile_01"));
        let dst_mobile = Store::open_in_memory().expect("dst mobile");
        let rep2 = dst_mobile
            .import_subscriptions(
                &all_id,
                ExchangeFormat::MobileSubscriptionsJson,
                &exported_mobile,
                200,
            )
            .expect("re-import mobile");
        assert_eq!(rep2.subscriptions_imported, 1);

        // Playlist URL list (.txt) export & import round-trip.
        let fav_id = PlaylistId::try_new(FAVORITES_PLAYLIST_ID).expect("fav");
        let v1 = sample_video("urlVid001", "First", "UC_mobile_01", Some(300));
        let v2 = sample_video("urlVid002", "Second", "UC_mobile_01", Some(400));
        src.add_playlist_item(
            &fav_id,
            &PlaylistEntry {
                entry_id: "u1".to_owned(),
                video: v1,
                position: 0,
                added_at_unix: 101,
            },
            DuplicatePolicy::SkipIfPresent,
        )
        .expect("add u1");
        src.add_playlist_item(
            &fav_id,
            &PlaylistEntry {
                entry_id: "u2".to_owned(),
                video: v2,
                position: 1,
                added_at_unix: 102,
            },
            DuplicatePolicy::SkipIfPresent,
        )
        .expect("add u2");

        let url_list = src.export_playlist_url_list(&fav_id).expect("export txt");
        assert_eq!(
            url_list,
            "https://www.youtube.com/watch?v=urlVid001\nhttps://www.youtube.com/watch?v=urlVid002\n"
        );
        let dst_txt = Store::open_in_memory().expect("dst txt");
        let txt_rep = dst_txt
            .import_playlist_url_list(&fav_id, &url_list, 300)
            .expect("import txt");
        assert_eq!(txt_rep.playlist_items_imported, 2);

        // Search history JSON export + import (portable & Takeout "Searched for ...").
        src.record_search_query("rust graphics", 400).expect("sh1");
        src.record_search_query("sqlite fts5", 410).expect("sh2");
        let sh_json = src.export_search_history_json().expect("export sh");
        let dst_sh = Store::open_in_memory().expect("dst sh");
        let sh_rep = dst_sh
            .import_search_history_json(&sh_json, 500)
            .expect("import sh");
        assert_eq!(sh_rep.search_history_imported, 2);

        let takeout_sh = r#"[{"title": "Searched for native audio dsp"}]"#;
        let takeout_rep = dst_sh
            .import_search_history_json(takeout_sh, 510)
            .expect("import takeout sh");
        assert_eq!(takeout_rep.search_history_imported, 1);
        assert!(
            dst_sh
                .list_search_history(Some("native audio"), 5)
                .expect("list sh")
                .iter()
                .any(|e| e.query == "native audio dsp")
        );

        // Full ZIP archive backup includes study notes & saved searches cleanly.
        src.upsert_study_note(&ecclesia_tube_core::StudyNoteRecord {
            id: "bn-1".to_owned(),
            video_id: VideoId::try_new("urlVid001").expect("v"),
            video_title: "First".to_owned(),
            timestamp_secs: 42,
            body: "Key takeaway".to_owned(),
            created_at_unix: 600,
            updated_at_unix: 600,
        })
        .expect("note");
        src.save_search(&ecclesia_tube_core::SavedSearch {
            id: "bs-1".to_owned(),
            label: "Lectures".to_owned(),
            query: "systems".to_owned(),
            filters: ecclesia_tube_core::SearchFilters::default(),
            created_at_unix: 601,
        })
        .expect("saved");

        let backup = src.export_full_backup_bytes(700).expect("backup");
        let restored = Store::open_in_memory().expect("restored");
        let full_rep = restored.import_full_backup_bytes(&backup).expect("restore");
        assert_eq!(full_rep.study_notes_imported, 1);
        assert_eq!(full_rep.saved_searches_imported, 1);
        assert_eq!(restored.list_study_notes(None).expect("notes").len(), 1);
        assert_eq!(restored.list_saved_searches().expect("saved").len(), 1);
    }

    #[test]
    fn youtube_takeout_zip_html_freeshow_and_ndjson_importers_work() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        use zip::{CompressionMethod, ZipWriter};

        let store = Store::open_in_memory().expect("store");
        let all_id = ProfileId::try_new(ALL_CHANNELS_PROFILE_ID).expect("all");

        // 1. Full Google Takeout YouTube ZIP archive
        let mut yt_buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut yt_buf);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

            zw.start_file(
                "Takeout/YouTube and YouTube Music/subscriptions/subscriptions.csv",
                opts,
            )
            .expect("subs entry");
            zw.write_all(
                b"Channel Id,Channel Url,Channel Title\nUC1JTQBa5QxZCpXrFSkMxmPw,https://www.youtube.com/channel/UC1JTQBa5QxZCpXrFSkMxmPw,Grace Media\n",
            )
            .expect("write subs");

            zw.start_file(
                "Takeout/YouTube and YouTube Music/playlists/Sunday Sermons-videos.csv",
                opts,
            )
            .expect("pl entry");
            zw.write_all(
                b"Video ID,Playlist Video Creation Timestamp\nzVBHOKJgouI,2024-03-25T20:42:08+00:00\nW0KdKhTeVKM,2024-03-25T20:42:28+00:00\n",
            )
            .expect("write pl");

            zw.start_file(
                "Takeout/YouTube and YouTube Music/history/watch-history.json",
                opts,
            )
            .expect("hist entry");
            zw.write_all(
                br#"[{"title":"Watched Morning Study","titleUrl":"https://www.youtube.com/watch?v=zVBHOKJgouI","subtitles":[{"name":"Grace Media","url":"https://www.youtube.com/channel/UC1JTQBa5QxZCpXrFSkMxmPw"}],"time":"2026-07-24T12:34:56.000Z"}]"#,
            )
            .expect("write hist");

            zw.start_file(
                "Takeout/YouTube and YouTube Music/history/search-history.json",
                opts,
            )
            .expect("sh entry");
            zw.write_all(
                br#"[{"title":"Searched for church history lectures","time":"2026-05-14T18:30:00.000Z"}]"#,
            )
            .expect("write sh");

            zw.finish().expect("finish yt zip");
        }
        let yt_rep = store
            .import_youtube_export_bytes(&all_id, "takeout-2026.zip", yt_buf.get_ref(), 900)
            .expect("import yt zip");
        assert_eq!(yt_rep.subscriptions_imported, 1);
        assert_eq!(yt_rep.playlists_imported, 1);
        assert_eq!(yt_rep.playlist_items_imported, 2);
        assert_eq!(yt_rep.history_imported, 1);
        assert_eq!(yt_rep.search_history_imported, 1);
        assert!(
            store
                .list_playlists()
                .expect("pls")
                .iter()
                .any(|p| p.title == "Sunday Sermons")
        );

        // 2. YouTube Takeout HTML watch history
        let html = br#"<html><body>Watched <a href="https://www.youtube.com/watch?v=CROsRH_tC9k">Evening Teaching &amp; Prayer</a></body></html>"#;
        let html_rep = store
            .import_youtube_export_bytes(&all_id, "watch-history.html", html, 910)
            .expect("import html");
        assert_eq!(html_rep.history_imported, 1);

        // 3. FreeShow `.project` ZIP bundle containing `data.json` with YouTube items
        let mut fs_buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut fs_buf);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zw.start_file("data.json", opts).expect("data.json");
            zw.write_all(
                br#"{
                    "project": {
                        "name": "Sunday Morning Service",
                        "shows": [
                            {"id": "zVBHOKJgouI", "type": "youtube", "name": "Opening Countdown"},
                            {"id": "https://youtu.be/CROsRH_tC9k", "type": "youtube", "name": "Missions Clip"}
                        ]
                    },
                    "shows": {
                        "sermon": {
                            "name": "Sermon Slides",
                            "media": {
                                "m1": {"path": "https://www.youtube.com/embed/W0KdKhTeVKM", "name": "Closing Illustration"}
                            }
                        }
                    }
                }"#,
            )
            .expect("write freeshow json");
            zw.finish().expect("finish fs zip");
        }
        let fs_rep = store
            .import_freeshow_export_bytes("Sunday Morning.project", fs_buf.get_ref(), 920)
            .expect("import freeshow zip");
        assert_eq!(fs_rep.playlists_imported, 1);
        assert_eq!(fs_rep.playlist_items_imported, 3);
        assert!(
            store
                .list_playlists()
                .expect("pls")
                .iter()
                .any(|p| p.title == "FreeShow: Sunday Morning Service")
        );

        // 4. Auto-detect NDJSON `.db` backup containing playlist + history records
        let ndjson = concat!(
            r#"{"_id":"pl-nd-1","playlistName":"Archive Talks","videos":[{"videoId":"zVBHOKJgouI","title":"Archive 1","author":"Speaker","authorId":"UC1JTQBa5QxZCpXrFSkMxmPw"}]}"#,
            "\n",
            r#"{"videoId":"W0KdKhTeVKM","title":"Watched Item","author":"Speaker","authorId":"UC1JTQBa5QxZCpXrFSkMxmPw","watchProgress":45,"timeWatched":1700000000}"#,
            "\n"
        );
        let nd_rep = store
            .import_auto_ndjson_db(&all_id, ndjson, 930)
            .expect("import ndjson");
        assert_eq!(nd_rep.playlists_imported, 1);
        assert_eq!(nd_rep.playlist_items_imported, 1);
        assert_eq!(nd_rep.history_imported, 1);
    }

    #[test]
    fn local_media_library_crud_and_year_recap_analytics_work() {
        use ecclesia_tube_core::{
            LocalMediaFolder, LocalMediaItem, LocalMediaKind, PlaybackSessionEvent,
            PlaybackSourceKind, RecapPeriod,
        };

        let store = Store::open_in_memory().expect("open");

        // Folder + local media items CRUD
        let folder = LocalMediaFolder {
            path: "C:/Media/Music".to_owned(),
            label: "Music".to_owned(),
            media_filter: "all".to_owned(),
            added_at_unix: 1_767_225_600, // 2026-01-01 00:00:00 UTC
            last_scanned_unix: None,
        };
        store
            .add_local_media_folder(&folder)
            .expect("add local folder");
        assert_eq!(store.list_local_media_folders().expect("folders").len(), 1);

        let track = LocalMediaItem {
            id: "local-track-01".to_owned(),
            path: "C:/Media/Music/Choir - Morning Grace.flac".to_owned(),
            title: "Morning Grace".to_owned(),
            artist: "Choir".to_owned(),
            album: "Worship".to_owned(),
            media_kind: LocalMediaKind::Music,
            extension: "flac".to_owned(),
            file_size_bytes: 28_000_000,
            duration_secs: Some(320),
            modified_unix: 1_767_225_600,
            resume_secs: 0,
            play_count: 0,
            last_played_unix: None,
            folder_path: "C:/Media/Music".to_owned(),
            is_favorite: false,
        };
        store.upsert_local_media_item(&track).expect("upsert item");
        store
            .update_local_media_progress("local-track-01", 310, Some(320), true, 1_770_000_000)
            .expect("update progress");
        assert!(
            store
                .toggle_local_media_favorite("local-track-01")
                .expect("toggle fav")
        );
        let loaded = store
            .get_local_media_item("local-track-01")
            .expect("get")
            .expect("present");
        assert_eq!(loaded.play_count, 1);
        assert!(loaded.is_favorite);

        // Playback sessions across consecutive days in 2026
        let day1 = 1_770_012_000_i64; // Feb 2026
        let day2 = day1 + 86_400;
        let day3 = day2 + 86_400;
        for (idx, ts) in [day1, day2, day3].into_iter().enumerate() {
            store
                .record_playback_session(&PlaybackSessionEvent {
                    id: format!("sess-{idx}"),
                    media_id: "vid-sermon-1".to_owned(),
                    title: "Faith and Wisdom Teaching".to_owned(),
                    creator_id: "UC_teach_01".to_owned(),
                    creator_name: "Teaching Channel".to_owned(),
                    thumbnail_url: None,
                    local_path: None,
                    source_kind: PlaybackSourceKind::OnlineVideo,
                    watched_secs: 1_800,
                    played_at_unix: ts,
                })
                .expect("record session");
        }

        let years = store.available_recap_years().expect("years");
        assert!(years.contains(&2026));

        let recap = store
            .compute_year_recap(RecapPeriod::Year(2026), day3 + 3600)
            .expect("compute recap");
        assert!(recap.total_watch_secs >= 5_710);
        assert_eq!(recap.total_videos_watched, 1);
        assert_eq!(recap.total_local_media_plays, 1);
        assert!(recap.longest_streak_days >= 3);
        assert!(!recap.top_channels.is_empty());
        assert_eq!(recap.top_channels[0].channel_name, "Teaching Channel");
        assert!(recap.format_split.total_online_secs() >= 5_400);
        assert!(recap.format_split.total_local_secs() >= 310);
    }
}
