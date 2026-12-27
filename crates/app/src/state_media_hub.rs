//! Extended `AppStore` actions powering the dedicated Local Media Workspace, multi-platform
//! universal stream playback, next-item stream prefetch, 10-band EQ, HDR/upscaling shaders,
//! PotPlayer/mpv-surpassing Subtitle Studio & Dual Subtitles, lossless A-B clip/audio export,
//! offline Whisper subtitle generation, external drop-in locale packs, and the 100% local
//! Visual Year in Review (Recap) story replay.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ecclesia_tube_core::{
    AudioEqPreset, AudioEqualizerSettings, ChannelId, FeedKind, HdrToneMappingMode,
    LocalMediaFolder, LocalMediaItem, LocalMediaKind, MediaPlatformKind, MediaSource,
    PlaybackSessionEvent, PlaybackSourceKind, PlaybackState, Profile, ProfileId,
    QueueInsertPosition, RecapPeriod, StudyNoteRecord, SubtitleAlignX, SubtitleAlignY,
    SubtitleAssOverride, SubtitleBorderStyle, SubtitleStylePreset, SubtitleStyleSettings,
    VideoDetails, VideoId, VideoPlayability, VideoQualityShaderSettings, VideoSummary,
    VideoUpscalePreset, WorkspaceKind, YearRecapSummary, build_local_media_item,
    format_recap_duration, local_media_id_for_path, parse_media_filename_metadata,
    scan_local_media_directory,
};
use ecclesia_tube_downloads::{
    ClipExportFormat, ClipExportRequest, discover_ffmpeg_binary, export_ab_clip,
};
use ecclesia_tube_packs::{inspect_whisper_pack, transcribe_media_with_whisper};
use ecclesia_tube_platform::open_folder_in_shell;
use ecclesia_tube_player::select_media_streams_with_prefs;
use ecclesia_tube_store::{ALL_CHANNELS_PROFILE_ID, LOCAL_MEDIA_PROFILE_ID};
use nsh_core::file_dialog::FileFilter;
use nsh_core::prelude::*;

use crate::state::{
    AppRoute, AppStore, LocalMediaFilter, LocalMediaSort, resolve_screenshot_directory, unix_now,
};
use crate::ui::i18n::{
    UiLocale, export_english_template_json, import_external_locale_json, load_external_locale_packs,
};

/// Total slide count in the Visual Year in Review (Recap) story replay deck.
pub(crate) const RECAP_SLIDE_COUNT: usize = 8;

/// Auto-advance interval per story slide when Recap Auto-Play is active.
const RECAP_AUTO_ADVANCE_MS: u64 = 6_500;

impl AppStore {
    // =========================================================================
    // 1. LOCAL MEDIA WORKSPACE & ONLINE/LOCAL WORKSPACE SWITCHING
    // =========================================================================

    /// Returns `true` when the currently active workspace is a dedicated Local Media workspace.
    #[must_use]
    pub(crate) fn is_local_workspace(&self) -> bool {
        let active_id = self.active_profile_id.get();
        self.profiles.with(|list| {
            list.iter()
                .find(|p| p.id == active_id)
                .map(Profile::is_local_media)
                .unwrap_or_else(|| active_id.as_str() == LOCAL_MEDIA_PROFILE_ID)
        })
    }

    /// Untracked check of whether the active workspace is Local Media.
    #[must_use]
    pub(crate) fn is_local_workspace_untracked(&self) -> bool {
        let active_id = self.active_profile_id.get_untracked();
        self.profiles.with_untracked(|list| {
            list.iter()
                .find(|p| p.id == active_id)
                .map(Profile::is_local_media)
                .unwrap_or_else(|| active_id.as_str() == LOCAL_MEDIA_PROFILE_ID)
        })
    }

    /// Switches immediately into the built-in dedicated Local Media workspace.
    pub(crate) fn switch_to_local_workspace(&self) {
        if let Ok(local_id) = ProfileId::try_new(LOCAL_MEDIA_PROFILE_ID) {
            self.switch_profile(local_id);
        }
        self.navigate(AppRoute::LocalMedia);
    }

    /// Switches immediately back into the built-in Online `All Channels` workspace.
    pub(crate) fn switch_to_online_workspace(&self) {
        if let Ok(all_id) = ProfileId::try_new(ALL_CHANNELS_PROFILE_ID) {
            self.switch_profile(all_id);
        }
        if matches!(self.current_route_untracked(), AppRoute::LocalMedia) {
            self.navigate(AppRoute::Subscriptions);
        }
    }

    /// Toggles cleanly between the Online (`All Channels`) and Local Media workspaces.
    pub(crate) fn toggle_local_online_workspace(&self) {
        if self.is_local_workspace_untracked() {
            self.switch_to_online_workspace();
        } else {
            self.switch_to_local_workspace();
        }
    }

    /// Creates a new custom Online or Local Media workspace profile and activates it.
    pub(crate) fn create_workspace_with_kind(&self, kind: WorkspaceKind) {
        let name = self.new_profile_name.get_untracked();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let seq = self.alloc_seq();
        let Ok(id) = ProfileId::try_new(format!("profile-{seq}")) else {
            return;
        };
        let badge_token = match kind {
            WorkspaceKind::Online => "icon-blue",
            WorkspaceKind::LocalMedia => "icon-teal",
        };
        let badge_hex = self
            .palette
            .with_untracked(|p| p.hex(badge_token).to_owned());
        let profile = Profile {
            id: id.clone(),
            name: trimmed.to_owned(),
            badge_color_hex: badge_hex,
            is_all_channels: false,
            kind,
            created_at_unix: unix_now(),
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.create_profile(&profile);
            }
        });
        self.profiles.update(|list| list.push(profile));
        self.new_profile_name.set(String::new());
        self.switch_profile(id);
    }

    /// Opens a native multi-file picker for local video, music, and audio files, indexes them
    /// into SQLite, plays the first file immediately in `libmpv`, and queues the rest.
    pub(crate) fn open_local_media_files_picker(&self) {
        if self.is_in_memory {
            self.status_toast.set(Some(
                "Local file picker unavailable in test mode.".to_owned(),
            ));
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let Ok(paths) = file_dialog()
                .title("Open Local Video, Music, or Audio Files")
                .filter(FileFilter::new(
                    "All Supported Media",
                    [
                        "mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "flv", "ts", "m2ts",
                        "mp3", "flac", "wav", "opus", "ogg", "m4a", "aac", "wma", "aiff", "alac",
                        "m3u", "m3u8",
                    ],
                ))
                .filter(FileFilter::new(
                    "Video Files",
                    ["mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "ts"],
                ))
                .filter(FileFilter::new(
                    "Music & Audio Files",
                    [
                        "mp3", "flac", "wav", "opus", "ogg", "m4a", "aac", "aiff", "alac",
                    ],
                ))
                .open_files()
                .await
            else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let mut indexed = Vec::new();
            for p in &paths {
                if let Some(item) = build_local_media_item(p, "") {
                    indexed.push(item);
                }
            }
            if !indexed.is_empty() {
                this.db.with(|db| {
                    if let Some(store) = db.borrow().as_ref() {
                        let _ = store.upsert_local_media_items(&indexed);
                        if let Ok(all) = store.list_local_media_items(None) {
                            this.local_media_items.set(all);
                        }
                    }
                });
            }
            if let Some(first) = paths.first() {
                this.play_local_file_path(first);
            }
            if paths.len() > 1 {
                this.status_toast.set(Some(format!(
                    "Loaded {} local media files into Local Media library.",
                    paths.len()
                )));
            }
        });
    }

    /// Prompts for a local media folder, saves it in SQLite, and recursively indexes all
    /// videos, music, and audio files on a background worker.
    pub(crate) fn add_local_media_folder_picker(&self) {
        if self.is_in_memory {
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let Ok(Some(folder_path)) = file_dialog()
                .title("Add Local Video, Music, or Audio Folder")
                .open_folder()
                .await
            else {
                return;
            };
            let path_str = folder_path.to_string_lossy().into_owned();
            let label = folder_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| path_str.clone());
            let folder = LocalMediaFolder {
                path: path_str.clone(),
                label: label.clone(),
                media_filter: "all".to_owned(),
                added_at_unix: unix_now(),
                last_scanned_unix: None,
            };
            this.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.add_local_media_folder(&folder);
                    if let Ok(folders) = store.list_local_media_folders() {
                        this.local_media_folders.set(folders);
                    }
                }
            });
            this.scan_single_local_folder(folder_path);
        });
    }

    /// Scans one local media directory on a background worker and upserts discovered files.
    pub(crate) fn scan_single_local_folder(&self, folder_path: PathBuf) {
        self.local_media_scanning.set(true);
        let folder_str = folder_path.to_string_lossy().into_owned();
        let this = *self;
        self.spawn_on_root(async move {
            let scanned = blocking(move || scan_local_media_directory(&folder_path)).await;
            this.local_media_scanning.set(false);
            if let Ok(items) = scanned {
                let count = items.len();
                let now = unix_now();
                this.db.with(|db| {
                    if let Some(store) = db.borrow().as_ref() {
                        let _ = store.upsert_local_media_items(&items);
                        let _ = store.mark_local_folder_scanned(&folder_str, now);
                        if let Ok(folders) = store.list_local_media_folders() {
                            this.local_media_folders.set(folders);
                        }
                        if let Ok(all) = store.list_local_media_items(None) {
                            this.local_media_items.set(all);
                        }
                    }
                });
                this.status_toast.set(Some(format!(
                    "Indexed {count} local media files from folder."
                )));
            }
        });
    }

    /// Re-scans every configured folder in the Local Media workspace in the background.
    pub(crate) fn rescan_local_media_folders(&self) {
        let folders = self.local_media_folders.get_untracked();
        if folders.is_empty() {
            self.status_toast.set(Some(
                "No local media folders added yet. Click Add Folder to index your library."
                    .to_owned(),
            ));
            return;
        }
        self.local_media_scanning.set(true);
        let paths: Vec<PathBuf> = folders.iter().map(|f| PathBuf::from(&f.path)).collect();
        let this = *self;
        self.spawn_on_root(async move {
            let scanned = blocking(move || {
                let mut all = Vec::new();
                for p in &paths {
                    all.extend(scan_local_media_directory(p));
                }
                (paths, all)
            })
            .await;
            this.local_media_scanning.set(false);
            if let Ok((paths, items)) = scanned {
                let count = items.len();
                let now = unix_now();
                this.db.with(|db| {
                    if let Some(store) = db.borrow().as_ref() {
                        let _ = store.upsert_local_media_items(&items);
                        for p in &paths {
                            let s = p.to_string_lossy();
                            let _ = store.mark_local_folder_scanned(&s, now);
                        }
                        if let Ok(updated_folders) = store.list_local_media_folders() {
                            this.local_media_folders.set(updated_folders);
                        }
                        if let Ok(updated_items) = store.list_local_media_items(None) {
                            this.local_media_items.set(updated_items);
                        }
                    }
                });
                this.status_toast
                    .set(Some(format!("Rescan complete: {count} local media files.")));
            }
        });
    }

    /// Removes a watched folder from the Local Media workspace (never deletes files on disk).
    pub(crate) fn remove_local_media_folder(&self, folder_path: &str) {
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.remove_local_media_folder(folder_path, true);
                if let Ok(folders) = store.list_local_media_folders() {
                    self.local_media_folders.set(folders);
                }
                if let Ok(items) = store.list_local_media_items(None) {
                    self.local_media_items.set(items);
                }
            }
        });
        self.status_toast
            .set(Some("Removed folder from Local Media library.".to_owned()));
    }

    /// Toggles the favorite star on a local media item.
    pub(crate) fn toggle_local_media_favorite(&self, item_id: &str) {
        let mut next_fav = false;
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref()
                && let Ok(fav) = store.toggle_local_media_favorite(item_id)
            {
                next_fav = fav;
            }
        });
        self.local_media_items.update(|list| {
            if let Some(it) = list.iter_mut().find(|i| i.id == item_id) {
                it.is_favorite = next_fav;
            }
        });
    }

    /// Plays an arbitrary local filesystem video, music, or audio file directly in `libmpv`,
    /// indexing it in the Local Media library and recording a Year in Review session.
    pub(crate) fn play_local_file_path(&self, path: &Path) {
        if !path.is_file() {
            self.status_toast.set(Some(format!(
                "Local media file not found: {}",
                path.display()
            )));
            return;
        }
        let existing = self.local_media_items.with_untracked(|list| {
            let needle = path.to_string_lossy();
            list.iter().find(|i| i.path == needle.as_ref()).cloned()
        });
        let item = existing
            .or_else(|| build_local_media_item(path, ""))
            .unwrap_or_else(|| {
                let (title, artist, album) = parse_media_filename_metadata(path);
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("mp4")
                    .to_ascii_lowercase();
                LocalMediaItem {
                    id: local_media_id_for_path(path),
                    path: path.to_string_lossy().into_owned(),
                    title,
                    artist,
                    album,
                    media_kind: LocalMediaKind::Video,
                    extension: ext,
                    file_size_bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                    duration_secs: None,
                    modified_unix: unix_now(),
                    resume_secs: 0,
                    play_count: 0,
                    last_played_unix: None,
                    folder_path: String::new(),
                    is_favorite: false,
                }
            });
        self.play_local_media_item(&item);
    }

    /// Plays an indexed [`LocalMediaItem`] inside the pure-native `libmpv` Watch stage with
    /// resume position, full EQ/Subtitle Studio/Shaders support, and local Recap telemetry.
    pub(crate) fn play_local_media_item(&self, item: &LocalMediaItem) {
        let path = PathBuf::from(&item.path);
        if !path.is_file() {
            self.status_toast.set(Some(format!(
                "Local media file not found on disk: {}",
                item.path
            )));
            return;
        }
        let now = unix_now();
        let vid = VideoId::try_new(&item.id).unwrap_or_else(|_| {
            VideoId::try_new("local-media-item").unwrap_or_else(|_| unreachable!())
        });
        let fallback_ch = ChannelId::try_new("UC0000000001").unwrap_or_else(|_| unreachable!());
        let creator_name = if !item.artist.trim().is_empty() {
            item.artist.clone()
        } else if !item.album.trim().is_empty() {
            item.album.clone()
        } else {
            format!("Local {}", item.media_kind.display_label())
        };
        let audio_only = item.media_kind.is_audio_only();
        let details = VideoDetails {
            summary: VideoSummary {
                id: vid.clone(),
                title: item.title.clone(),
                channel_id: fallback_ch,
                channel_name: creator_name.clone(),
                duration_secs: item.duration_secs,
                view_count: Some(item.play_count.saturating_add(1)),
                published_unix: Some(item.modified_unix),
                thumbnail_url: None,
                kind: FeedKind::Videos,
                is_live: false,
                is_upcoming: false,
            },
            description: format!(
                "Local {} file ({})\nPath: {}\nSize: {}",
                item.media_kind.display_label(),
                item.extension.to_ascii_uppercase(),
                item.path,
                format_bytes_human(item.file_size_bytes),
            ),
            like_count: None,
            channel_verified: false,
            channel_avatar_url: None,
            chapters: Vec::new(),
            playability: VideoPlayability::Playable,
            related: Vec::new(),
        };

        self.active_media_platform.set(MediaPlatformKind::LocalFile);
        self.active_local_media_path.set(Some(path.clone()));
        self.active_local_media_id.set(Some(item.id.clone()));
        self.audio_only.set(audio_only);
        self.watch_video.set(Some(details));
        self.watch_manifest.set(None);
        self.watch_error.set(None);
        self.watch_loading.set(false);
        self.watch_transport_mode
            .set(format!("local {} (libmpv)", item.media_kind.as_str()));

        // Persist item, increment play count, and record a Year in Review playback session.
        let source_kind = match item.media_kind {
            LocalMediaKind::Music => PlaybackSourceKind::LocalMusic,
            LocalMediaKind::Audio => PlaybackSourceKind::LocalAudio,
            LocalMediaKind::Video | LocalMediaKind::Playlist => PlaybackSourceKind::LocalVideo,
        };
        let session_event = PlaybackSessionEvent {
            id: format!("local-{}-{now}", item.id),
            media_id: item.id.clone(),
            title: item.title.clone(),
            creator_id: format!("local:{}", creator_name.to_ascii_lowercase()),
            creator_name: creator_name.clone(),
            thumbnail_url: None,
            local_path: Some(item.path.clone()),
            source_kind,
            watched_secs: item
                .duration_secs
                .unwrap_or_else(|| item.resume_secs.max(120))
                .min(7200),
            played_at_unix: now,
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.upsert_local_media_item(item);
                let _ = store.update_local_media_progress(
                    &item.id,
                    item.resume_secs,
                    item.duration_secs,
                    true,
                    now,
                );
                let _ = store.record_playback_session(&session_event);
                if let Ok(all) = store.list_local_media_items(None) {
                    self.local_media_items.set(all);
                }
            }
        });

        self.publish_os_media_session(&item.title, &creator_name);
        self.navigate(AppRoute::Watch(vid));
        let active_id = self.active_tab_id.get_untracked();
        let tab_title = item.title.clone();
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                tab.title = tab_title;
                tab.playing_audio = true;
            }
        });

        if let Some(engine) = self.mpv_engine_arc() {
            let ps = self.settings.with_untracked(|s| s.player.clone());
            let looping = self.watch_looping.get_untracked();
            let start_f = item.resume_secs as f64;
            let packs_fallback = self.packs_dir.with(|d| d.clone());
            let this = *self;
            self.spawn_on_root(async move {
                let res = blocking(move || {
                    if engine.ensure_initialized().is_err() {
                        let _ = engine.reload_runtime(None, Some(packs_fallback));
                    }
                    engine.load_local_file(&path, start_f, &ps, audio_only, looping)
                })
                .await;
                match res {
                    Ok(Ok(())) => {
                        this.playback.update(|s| s.state = PlaybackState::Playing);
                        this.sync_sleep_inhibitor();
                        this.schedule_telemetry_tick();
                    }
                    Ok(Err(err)) => {
                        this.watch_error
                            .set(Some(format!("Local media playback failed: {err}")));
                    }
                    Err(err) => {
                        this.watch_error
                            .set(Some(format!("Local media worker interrupted: {err}")));
                    }
                }
            });
        }
    }

    // =========================================================================
    // 2. MULTI-PLATFORM UNIVERSAL URL PLAYBACK & NEXT-ITEM STREAM PREFETCH
    // =========================================================================

    /// Resolves and plays any non-YouTube universal URL (PeerTube, Odysee, Vimeo, Dailymotion,
    /// Internet Archive, Podcast RSS/Atom feed, direct HLS/DASH/MP4/FLAC stream, Twitch, Rumble)
    /// directly inside Ecclesia Tube's native `libmpv` Watch stage.
    pub(crate) fn open_external_media_url(&self, raw_url: String) {
        let trimmed = raw_url.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let Some(router) = self.router_arc() else {
            self.status_toast.set(Some(
                "Network extractor is unavailable in offline test mode.".to_owned(),
            ));
            return;
        };
        let detected = MediaPlatformKind::detect_from_input(&trimmed)
            .unwrap_or(MediaPlatformKind::DirectStream);
        self.active_media_platform.set(detected);
        self.active_local_media_path.set(None);
        self.active_local_media_id.set(None);
        self.watch_loading.set(true);
        self.watch_error.set(None);
        self.watch_transport_mode
            .set(format!("{} (resolving...)", detected.display_name()));

        let placeholder_vid =
            VideoId::try_new("universal-stream").unwrap_or_else(|_| unreachable!());
        self.navigate(AppRoute::Watch(placeholder_vid));

        let this = *self;
        self.spawn_on_root(async move {
            let url_bg = trimmed.clone();
            let res = blocking(move || router.extract_universal_url(&url_bg)).await;
            this.watch_loading.set(false);
            match res {
                Ok(Ok(universal)) => {
                    let platform = universal.platform;
                    let details = universal.details;
                    let manifest = universal.manifest;
                    let title = details.summary.title.clone();
                    let channel = details.summary.channel_name.clone();
                    let audio_only = manifest.video_streams.is_empty()
                        && manifest.hls_manifest_url.is_none()
                        && !manifest.audio_streams.is_empty();

                    this.active_media_platform.set(platform);
                    this.audio_only.set(audio_only);
                    this.watch_video.set(Some(details.clone()));
                    this.watch_manifest.set(Some(manifest.clone()));
                    this.watch_transport_mode
                        .set(format!("{} (libmpv)", platform.display_name()));

                    // For Podcast RSS feeds, enqueue all discovered episodes into Watch Queue.
                    if !universal.episodes.is_empty() {
                        let ep_count = universal.episodes.len();
                        let now = unix_now();
                        this.watch_queue_model.with(|q| {
                            let mut guard = q.borrow_mut();
                            for ep in universal.episodes.iter().skip(1).take(40) {
                                guard.enqueue(
                                    ep.clone(),
                                    QueueInsertPosition::AppendLast,
                                    Some(channel.clone()),
                                    now,
                                );
                            }
                            this.watch_queue
                                .set(guard.items().iter().map(|i| i.video.clone()).collect());
                        });
                        this.status_toast.set(Some(format!(
                            "Loaded {} podcast episodes from {}",
                            ep_count, channel
                        )));
                    }

                    let active_id = this.active_tab_id.get_untracked();
                    this.tabs.update(|tabs| {
                        if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                            tab.title = title.clone();
                            tab.route = AppRoute::Watch(details.summary.id.clone());
                        }
                    });
                    this.publish_os_media_session(&title, &channel);

                    if let Some(engine) = this.mpv_engine_arc() {
                        let ps = this.settings.with_untracked(|s| s.player.clone());
                        let looping = this.watch_looping.get_untracked();
                        let packs_fallback = this.packs_dir.with(|d| d.clone());
                        let m_bg = manifest.clone();
                        let load_res = blocking(move || {
                            if engine.ensure_initialized().is_err() {
                                let _ = engine.reload_runtime(None, Some(packs_fallback));
                            }
                            engine.load_manifest_with_autoplay(
                                &m_bg, &ps, 0.0, audio_only, looping, true,
                            )
                        })
                        .await;
                        match load_res {
                            Ok(Ok(())) => {
                                this.playback.update(|s| s.state = PlaybackState::Buffering);
                                this.sync_sleep_inhibitor();
                                this.schedule_telemetry_tick();
                            }
                            Ok(Err(err)) => {
                                this.watch_error.set(Some(format!(
                                    "{} playback failed: {err}",
                                    platform.display_name()
                                )));
                            }
                            Err(err) => {
                                this.watch_error
                                    .set(Some(format!("Playback worker error: {err}")));
                            }
                        }
                    }
                }
                Ok(Err(err)) => {
                    this.watch_error.set(Some(format!(
                        "Could not open {} URL: {err}",
                        detected.display_name()
                    )));
                    this.watch_transport_mode.set("error".to_owned());
                }
                Err(err) => {
                    this.watch_error
                        .set(Some(format!("Extractor task interrupted: {err}")));
                }
            }
        });
    }

    /// Asynchronously warms the stream manifest cache for the next queued video so advancing to
    /// the next queue item starts near-instantly (especially for 4K adaptive streams).
    pub(crate) fn prefetch_next_queued_stream(&self) {
        if self.is_in_memory {
            return;
        }
        let current_vid = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()));
        let next_vid = self.watch_queue.with_untracked(|queue| {
            if queue.is_empty() {
                return None;
            }
            if let Some(ref cur) = current_vid
                && let Some(pos) = queue.iter().position(|item| &item.id == cur)
            {
                return queue.get(pos + 1).map(|item| item.id.clone());
            }
            queue.first().map(|item| item.id.clone())
        });
        let Some(target_id) = next_vid else {
            return;
        };
        if current_vid.as_ref() == Some(&target_id) {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        self.spawn_on_root(async move {
            let _ = blocking(move || router.resolve_streams(&target_id)).await;
        });
    }

    // =========================================================================
    // 3. 10-BAND PARAMETRIC EQ, MONO DOWNMIX & HDR/SHARPENING SHADERS
    // =========================================================================

    /// Applies one of the 9 curated 10-band EQ presets (`VoiceClarity`, `Music`, `Cinema`, etc.).
    pub(crate) fn apply_audio_eq_preset(&self, preset: AudioEqPreset) {
        self.update_settings(|s| {
            let mono = s.player.enhancements.equalizer.mono_downmix;
            let mut next = AudioEqualizerSettings::from_preset(preset);
            next.mono_downmix = mono;
            s.player.enhancements.equalizer = next;
        });
        self.show_osd(format!("EQ Preset: {}", preset.display_name()));
    }

    /// Updates a single band (`0..10`) of the 10-band parametric equalizer in decibels.
    pub(crate) fn set_audio_eq_band(&self, band_index: usize, gain_db: f32) {
        if band_index >= 10 {
            return;
        }
        let clamped = gain_db.clamp(-12.0, 12.0);
        self.update_settings(|s| {
            s.player.enhancements.equalizer.enabled = true;
            s.player.enhancements.equalizer.preset = AudioEqPreset::Custom;
            s.player.enhancements.equalizer.bands_db[band_index] = clamped;
        });
    }

    /// Toggles the 10-band parametric equalizer on or off.
    pub(crate) fn set_audio_eq_enabled(&self, enabled: bool) {
        self.update_settings(|s| s.player.enhancements.equalizer.enabled = enabled);
    }

    /// Toggles Stereo-to-Mono downmix in `libmpv`.
    pub(crate) fn set_audio_mono_downmix(&self, enabled: bool) {
        self.update_settings(|s| s.player.enhancements.equalizer.mono_downmix = enabled);
        self.show_osd(if enabled {
            "Audio: Mono Downmix"
        } else {
            "Audio: Stereo"
        });
    }

    /// Resets the 10-band equalizer and mono downmix to flat defaults.
    pub(crate) fn reset_audio_equalizer(&self) {
        self.update_settings(|s| {
            s.player.enhancements.equalizer = AudioEqualizerSettings::default();
        });
        self.show_osd("Equalizer Reset (Flat)");
    }

    /// Updates HDR-to-SDR tone-mapping operator live in `libmpv`.
    pub(crate) fn set_hdr_tone_mapping(&self, mode: HdrToneMappingMode) {
        self.update_settings(|s| s.player.enhancements.shaders.hdr_tone_mapping = mode);
        self.show_osd(format!("HDR Tone-Map: {}", mode.display_name()));
    }

    /// Updates the video upscaling / CAS sharpening shader preset live in `libmpv`.
    pub(crate) fn set_video_upscale_preset(&self, preset: VideoUpscalePreset) {
        self.update_settings(|s| s.player.enhancements.shaders.upscale_preset = preset);
        self.show_osd(format!("Upscale Shader: {}", preset.display_name()));
    }

    /// Updates manual sharpening strength (`0.0..=1.0`) live in `libmpv`.
    pub(crate) fn set_video_sharpen_amount(&self, amount: f32) {
        let clamped = amount.clamp(0.0, 1.0);
        self.update_settings(|s| s.player.enhancements.shaders.sharpen_amount = clamped);
    }

    /// Toggles real-time debanding in `libmpv`.
    pub(crate) fn set_video_deband(&self, enabled: bool) {
        self.update_settings(|s| s.player.enhancements.shaders.deband_enabled = enabled);
    }

    /// Toggles automatic display ICC color profile support in `libmpv`.
    pub(crate) fn set_video_icc_auto(&self, enabled: bool) {
        self.update_settings(|s| s.player.enhancements.shaders.icc_profile_auto = enabled);
    }

    /// Resets HDR tone-mapping, debanding, and upscaling shader controls to defaults.
    pub(crate) fn reset_video_shaders(&self) {
        self.update_settings(|s| {
            s.player.enhancements.shaders = VideoQualityShaderSettings::default();
        });
        self.show_osd("Video Shaders Reset");
    }

    // =========================================================================
    // 4. SUBTITLE STUDIO (POTPLAYER / MPV-LAZY+) & DUAL SUBTITLES
    // =========================================================================

    /// Applies a one-click curated Subtitle Studio preset live in `libmpv`.
    pub(crate) fn apply_subtitle_style_preset(&self, preset: SubtitleStylePreset) {
        self.update_settings(|s| {
            let font = s.player.subtitle_style.font_family.clone();
            let mut next = preset.to_settings();
            next.font_family = font;
            s.player.caption_background_opacity = next.background_opacity;
            s.player.subtitle_style = next;
        });
        self.show_osd(format!("Subtitle Style: {}", preset.display_name()));
    }

    /// Updates Subtitle Studio styling via a closure, marking preset as `Custom` and applying live.
    pub(crate) fn update_subtitle_style(&self, mutate: impl FnOnce(&mut SubtitleStyleSettings)) {
        self.update_settings(|s| {
            mutate(&mut s.player.subtitle_style);
            s.player.subtitle_style.preset = SubtitleStylePreset::Custom;
        });
    }

    /// Updates subtitle background box opacity (`0..=100%`), automatically enabling `BackgroundBox`
    /// when raising opacity above `0%` from `OutlineAndShadow` so the box appears immediately.
    pub(crate) fn set_subtitle_background_opacity(&self, opacity_pct: u8) {
        let pct = opacity_pct.min(100);
        self.update_settings(|s| {
            let st = &mut s.player.subtitle_style;
            st.background_opacity = pct;
            if pct > 0 && matches!(st.border_style, SubtitleBorderStyle::OutlineAndShadow) {
                st.border_style = SubtitleBorderStyle::BackgroundBox;
            }
            st.preset = SubtitleStylePreset::Custom;
            s.player.caption_background_opacity = pct;
        });
    }

    /// Resets Subtitle Studio back to crisp cinema defaults.
    pub(crate) fn reset_subtitle_style(&self) {
        self.update_settings(|s| {
            s.player.subtitle_style = SubtitleStyleSettings::default();
            s.player.caption_font_scale_percent = 100;
            s.player.caption_background_opacity = 0;
            s.player.subtitle_delay_ms = 0;
        });
        self.show_osd("Subtitle Style Reset");
    }

    /// Sets Subtitle Studio border style (`OutlineAndShadow`, `OpaqueBox`, `BackgroundBox`).
    pub(crate) fn set_subtitle_border_style(&self, border_style: SubtitleBorderStyle) {
        self.update_settings(|s| {
            let st = &mut s.player.subtitle_style;
            st.border_style = border_style;
            match border_style {
                SubtitleBorderStyle::OutlineAndShadow => {
                    st.background_opacity = 0;
                }
                SubtitleBorderStyle::OpaqueBox | SubtitleBorderStyle::BackgroundBox => {
                    if st.background_opacity == 0 {
                        st.background_opacity = 78;
                    }
                }
            }
            st.preset = SubtitleStylePreset::Custom;
            s.player.caption_background_opacity = st.background_opacity;
        });
    }

    /// Sets horizontal subtitle alignment (`Left`, `Center`, `Right`).
    pub(crate) fn set_subtitle_align_x(&self, align: SubtitleAlignX) {
        self.update_subtitle_style(|st| st.align_x = align);
    }

    /// Sets vertical subtitle anchor (`Top`, `Center`, `Bottom`).
    pub(crate) fn set_subtitle_align_y(&self, align: SubtitleAlignY) {
        self.update_subtitle_style(|st| st.align_y = align);
    }

    /// Sets how Subtitle Studio interacts with embedded ASS/SSA subtitle styling.
    pub(crate) fn set_subtitle_ass_override(&self, mode: SubtitleAssOverride) {
        self.update_subtitle_style(|st| st.ass_override = mode);
    }

    /// Adjusts primary subtitle sync timing (`sub-delay`) by `delta_ms` milliseconds.
    pub(crate) fn adjust_subtitle_delay_ms(&self, delta_ms: i32) {
        let next = self
            .settings
            .with_untracked(|s| (s.player.subtitle_delay_ms + delta_ms).clamp(-10_000, 10_000));
        self.update_settings(|s| s.player.subtitle_delay_ms = next);
        let secs = f64::from(next) / 1000.0;
        self.show_osd(format!("Subtitle Sync: {secs:+.1} s"));
    }

    /// Resets primary subtitle sync delay to `0.0 s`.
    pub(crate) fn reset_subtitle_delay(&self) {
        self.update_settings(|s| s.player.subtitle_delay_ms = 0);
        self.show_osd("Subtitle Sync: 0.0 s");
    }

    /// Selects a secondary subtitle language track for simultaneous Dual Subtitles (`secondary-sid`).
    pub(crate) fn select_secondary_caption_track(&self, language_code: Option<String>) {
        self.active_secondary_caption_lang
            .set(language_code.clone());
        self.update_settings(|s| s.player.secondary_caption_language = language_code.clone());
        if let Some(engine) = self.mpv_engine_arc() {
            if let Some(ref lang) = language_code {
                let cap_url = self.watch_manifest.with_untracked(|opt| {
                    opt.as_ref().and_then(|m| {
                        m.captions
                            .iter()
                            .find(|c| c.language_code.eq_ignore_ascii_case(lang))
                            .map(|c| (c.url.clone(), c.label.clone()))
                    })
                });
                if let Some((url, label)) = cap_url {
                    let _ = engine.load_secondary_subtitle_url(&url, Some(&label));
                } else {
                    let _ = engine.select_secondary_caption(Some(lang.as_str()));
                }
            } else {
                let _ = engine.select_secondary_caption(None);
            }
        }
        self.show_osd(match language_code {
            Some(ref lang) => format!("Dual Subtitle (2nd): {lang}"),
            None => "Dual Subtitle (2nd): Off".to_owned(),
        });
    }

    /// Prompts for a local `.vtt`/`.srt`/`.ass` subtitle file and attaches it as the Secondary
    /// Dual Subtitle track (`secondary-sid`).
    pub(crate) fn load_secondary_subtitle_file(&self) {
        if self.is_in_memory {
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let Ok(Some(path)) = file_dialog()
                .title("Load Secondary Subtitle File (Dual Subtitles)")
                .filter(FileFilter::new("Subtitles", ["vtt", "srt", "ass", "ssa"]))
                .open_file()
                .await
            else {
                return;
            };
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Secondary".to_owned());
            if let Some(engine) = this.mpv_engine_arc() {
                let _ = engine.add_external_subtitle_file(&path, true);
            }
            this.active_secondary_caption_lang.set(Some(label.clone()));
            this.show_osd(format!("Dual Subtitle loaded: {label}"));
        });
    }

    // =========================================================================
    // 5. LOSSLESS A-B CLIP / AUDIO EXPORT, SNAPSHOT STUDY NOTES & WHISPER STT
    // =========================================================================

    /// Exports the active `A -> B` loop segment as a lossless video clip, re-encoded MP4, or
    /// standalone MP3/Opus/M4A audio snippet using `ffmpeg`.
    pub(crate) fn export_ab_clip_dialog(&self, format: ClipExportFormat) {
        if self.is_in_memory {
            return;
        }
        let Some(ab) = self.playback.with_untracked(|p| p.ab_loop) else {
            self.status_toast.set(Some(
                "Set both Point A and Point B first before exporting a clip.".to_owned(),
            ));
            return;
        };
        let start_secs = ab.start.as_secs_f64();
        let end_secs = ab.end.as_secs_f64();
        if end_secs <= start_secs + 0.1 {
            self.status_toast
                .set(Some("Point B must be after Point A.".to_owned()));
            return;
        }

        let packs_dir = self.packs_dir.with(|d| d.clone());
        let Some(ffmpeg_path) = discover_ffmpeg_binary(Some(&packs_dir)) else {
            self.status_toast.set(Some(
                "FFmpeg was not found. Install the Extractor & Downloads pack or FFmpeg in PATH."
                    .to_owned(),
            ));
            return;
        };

        // Resolve source media input: prefer local file path, else active resolved stream URL.
        let (input_source, audio_input_source) =
            if let Some(local) = self.active_local_media_path.get_untracked() {
                (local.to_string_lossy().into_owned(), None)
            } else if let Some(manifest) = self.watch_manifest.get_untracked() {
                let ps = self.settings.with_untracked(|s| s.player.clone());
                let Some(sel) = select_media_streams_with_prefs(
                    &manifest,
                    ps.default_quality,
                    ps.format_mode,
                    ps.default_audio_language.as_deref(),
                    ps.enhancements.preferred_codec,
                    ps.enhancements.disable_high_framerate,
                ) else {
                    self.status_toast
                        .set(Some("No active stream available to clip.".to_owned()));
                    return;
                };
                if format.is_audio_only() {
                    if let Some(audio) = sel.audio {
                        (audio.url.clone(), None)
                    } else if let Some(sep_audio) = sel.separate_audio_url {
                        (sep_audio.to_owned(), None)
                    } else {
                        (sel.primary_url.to_owned(), None)
                    }
                } else if let Some(video) = sel.video {
                    (video.url.clone(), sel.audio.map(|a| a.url.clone()))
                } else {
                    (
                        sel.primary_url.to_owned(),
                        sel.separate_audio_url.map(str::to_owned),
                    )
                }
            } else {
                self.status_toast.set(Some(
                    "Load a local file or stream before exporting an A-B clip.".to_owned(),
                ));
                return;
            };

        let base_title = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.title.clone()))
            .unwrap_or_else(|| "clip".to_owned());
        let safe_stem: String = base_title
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(40)
            .collect();
        let ext = format.file_extension();
        let suggested = format!(
            "{safe_stem}_{}s-{}s.{ext}",
            start_secs.round() as u64,
            end_secs.round() as u64
        );

        let this = *self;
        self.spawn_on_root(async move {
            let Ok(Some(output_path)) = file_dialog()
                .title(format!("Export {}", format.display_name()))
                .file_name(suggested)
                .filter(FileFilter::new(format.display_name(), [ext]))
                .save_file()
                .await
            else {
                return;
            };
            this.clip_export_busy.set(true);
            this.clip_export_status
                .set(Some(format!("Exporting {}...", format.display_name())));
            let req = ClipExportRequest {
                input_source,
                start_secs,
                end_secs,
                output_path,
                format,
                audio_input_source,
            };
            let res = blocking(move || export_ab_clip(&ffmpeg_path, &req)).await;
            this.clip_export_busy.set(false);
            match res {
                Ok(Ok(outcome)) => {
                    let msg = format!(
                        "Exported {:.1}s clip ({}) to {}",
                        outcome.duration_secs,
                        format_bytes_human(outcome.bytes_written),
                        outcome.output_path.display()
                    );
                    this.clip_export_status.set(Some(msg.clone()));
                    this.status_toast.set(Some(msg));
                }
                Ok(Err(err)) => {
                    let msg = format!("Clip export failed: {err}");
                    this.clip_export_status.set(Some(msg.clone()));
                    this.status_toast.set(Some(msg));
                }
                Err(err) => {
                    this.clip_export_status
                        .set(Some(format!("Clip export interrupted: {err}")));
                }
            }
        });
    }

    /// Adds a timestamped study note at the current playhead and captures an accompanying frame
    /// screenshot PNG when `libmpv` has an active video frame.
    pub(crate) fn add_study_note_with_snapshot(&self) {
        let Some(video) = self.watch_video.get_untracked() else {
            return;
        };
        let ts = self.playback_pos_secs.get_untracked().max(0.0) as u64;
        let draft = self.study_note_draft.get_untracked();
        let trimmed = draft.trim();
        let mut snapshot_suffix = String::new();

        if !self.is_in_memory
            && let Some(engine) = self.mpv_engine_arc()
            && let Ok(png_bytes) = engine.capture_frame_png()
        {
            let custom_dir = self
                .settings
                .with_untracked(|s| s.player.screenshot_folder_path.clone());
            let dir = resolve_screenshot_directory(custom_dir.as_deref()).join("study_notes");
            if std::fs::create_dir_all(&dir).is_ok() {
                let fname = format!("{}_{}s_{}.png", video.summary.id.as_str(), ts, unix_now());
                let full = dir.join(&fname);
                if std::fs::write(&full, &png_bytes).is_ok() {
                    snapshot_suffix = format!(" [Snapshot: {fname}]");
                }
            }
        }

        let body = if trimmed.is_empty() {
            format!(
                "Key moment at {}{snapshot_suffix}",
                format_recap_duration(ts)
            )
        } else {
            format!("{trimmed}{snapshot_suffix}")
        };
        let now = unix_now();
        let seq = self.alloc_seq();
        let note = StudyNoteRecord {
            id: format!("note-{seq}"),
            video_id: video.summary.id.clone(),
            video_title: video.summary.title.clone(),
            timestamp_secs: ts,
            body,
            created_at_unix: now,
            updated_at_unix: now,
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.upsert_study_note(&note);
            }
        });
        self.study_notes.update(|list| {
            list.push(note);
            list.sort_by_key(|n| (n.timestamp_secs, n.created_at_unix));
        });
        self.study_note_draft.set(String::new());
        self.status_toast.set(Some(if snapshot_suffix.is_empty() {
            "Added timestamped study note.".to_owned()
        } else {
            "Added timestamped study note with frame snapshot.".to_owned()
        }));
    }

    /// Copies all study notes for the active video as clean Markdown to the clipboard.
    pub(crate) fn copy_all_study_notes_markdown(&self) {
        let notes = self.study_notes.get_untracked();
        if notes.is_empty() {
            self.status_toast
                .set(Some("No study notes to copy for this video.".to_owned()));
            return;
        }
        let title = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.title.clone()))
            .unwrap_or_else(|| "Study Notes".to_owned());
        let mut md = format!("# {title}\n\n");
        for n in &notes {
            let mins = n.timestamp_secs / 60;
            let secs = n.timestamp_secs % 60;
            md.push_str(&format!("- **[{mins:02}:{secs:02}]** {}\n", n.body));
        }
        drop(set_clipboard_text(md));
        self.status_toast.set(Some(format!(
            "Copied {} study notes as Markdown.",
            notes.len()
        )));
    }

    /// Scans the optional offline Whisper CLI & GGML models folder (`packs/offline-transcription`).
    pub(crate) fn refresh_whisper_status(&self) {
        let packs_dir = self.packs_dir.with(|d| d.clone());
        let status = inspect_whisper_pack(&packs_dir);
        self.whisper_status.set(Some(status));
    }

    /// Generates offline WebVTT subtitles & searchable SQLite transcripts using the optional
    /// local Whisper CLI pack for the active local file or completed offline download.
    pub(crate) fn generate_whisper_subtitles(&self, lang_tag: Option<String>) {
        if self.is_in_memory {
            return;
        }
        let media_path = self.active_local_media_path.get_untracked().or_else(|| {
            let vid = self
                .watch_video
                .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()))?;
            self.downloads.with_untracked(|list| {
                list.iter()
                    .find(|d| d.video_id == vid && d.output_path.is_some())
                    .and_then(|d| d.output_path.as_ref().map(PathBuf::from))
            })
        });
        let Some(media_path) = media_path else {
            self.status_toast.set(Some(
                "Offline Whisper works on local files or downloaded videos. Download the video or open a local file first."
                    .to_owned(),
            ));
            return;
        };

        let packs_dir = self.packs_dir.with(|d| d.clone());
        let tier = self.whisper_model_tier.get_untracked();
        let ffmpeg = discover_ffmpeg_binary(Some(&packs_dir));
        let vid_for_db = self.watch_video.with_untracked(|v| {
            v.as_ref()
                .map(|d| (d.summary.id.clone(), d.summary.title.clone()))
        });

        self.whisper_busy.set(true);
        self.status_toast.set(Some(format!(
            "Running offline Whisper ({}) transcription...",
            tier.display_name()
        )));
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || {
                transcribe_media_with_whisper(
                    &packs_dir,
                    &media_path,
                    tier,
                    lang_tag.as_deref(),
                    ffmpeg.as_deref(),
                )
            })
            .await;
            this.whisper_busy.set(false);
            match res {
                Ok(Ok((vtt_path, cues))) => {
                    let cue_count = cues.len();
                    if let Some(engine) = this.mpv_engine_arc() {
                        let _ = engine.add_external_subtitle_file(&vtt_path, false);
                    }
                    this.captions_enabled.set(true);
                    this.active_caption_lang
                        .set(Some(format!("Whisper ({})", tier.display_name())));
                    this.transcript_cues.set(cues.clone());
                    if let Some((vid, title)) = vid_for_db {
                        this.db.with(|db| {
                            if let Some(store) = db.borrow().as_ref() {
                                let _ = store.save_transcript(
                                    &vid,
                                    "whisper",
                                    &title,
                                    &cues,
                                    unix_now(),
                                );
                            }
                        });
                    }
                    this.status_toast.set(Some(format!(
                        "Generated {cue_count} offline Whisper subtitle cues."
                    )));
                }
                Ok(Err(err)) => {
                    this.status_toast
                        .set(Some(format!("Offline Whisper unavailable: {err}")));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Whisper worker interrupted: {err}")));
                }
            }
        });
    }

    // =========================================================================
    // 6. EXTERNAL DROP-IN LOCALE PACKS
    // =========================================================================

    /// Returns the local directory scanned for external community drop-in locale JSON packs.
    #[must_use]
    pub(crate) fn external_locales_dir(&self) -> PathBuf {
        data_dir()
            .unwrap_or_else(|| std::env::temp_dir().join("ecclesia-tube"))
            .join("locales")
    }

    /// Scans `<data_dir>/locales/*.json` and merges any external drop-in community translations.
    pub(crate) fn refresh_external_locales(&self) -> usize {
        if self.is_in_memory {
            return 0;
        }
        let dir = self.external_locales_dir();
        let loaded = load_external_locale_packs(&dir);
        self.locale_catalog_rev.update(|r| *r = r.wrapping_add(1));
        loaded
    }

    /// Prompts for a community `<bcp47>.json` locale file, validates and installs it into the
    /// local locales directory, and activates it live.
    pub(crate) fn import_external_locale_pack_dialog(&self) {
        if self.is_in_memory {
            return;
        }
        let dir = self.external_locales_dir();
        let this = *self;
        self.spawn_on_root(async move {
            let Ok(Some(path)) = file_dialog()
                .title("Import Community Language Pack (.json)")
                .filter(FileFilter::new("Locale JSON", ["json"]))
                .open_file()
                .await
            else {
                return;
            };
            let tag = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("custom")
                .to_owned();
            let raw = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Failed to read locale JSON: {err}")));
                    return;
                }
            };
            match import_external_locale_json(&dir, &tag, &raw) {
                Ok(meta) => {
                    this.locale_catalog_rev.update(|r| *r = r.wrapping_add(1));
                    this.set_ui_locale(UiLocale::from_tag(&meta.tag));
                    this.status_toast.set(Some(format!(
                        "Imported language pack `{}` ({} translated strings).",
                        meta.tag, meta.translated_keys
                    )));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Invalid locale pack: {err}")));
                }
            }
        });
    }

    /// Saves the complete English `en.json` string table as a starter template for community
    /// translators targeting any language on earth.
    pub(crate) fn export_locale_template_dialog(&self) {
        if self.is_in_memory {
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let Ok(Some(path)) = file_dialog()
                .title("Export English Translation Template (en.json)")
                .file_name("ecclesia-tube-en-template.json")
                .filter(FileFilter::new("Locale JSON", ["json"]))
                .save_file()
                .await
            else {
                return;
            };
            match std::fs::write(&path, export_english_template_json()) {
                Ok(()) => {
                    this.status_toast.set(Some(format!(
                        "Exported translation template to {}",
                        path.display()
                    )));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Template export failed: {err}")));
                }
            }
        });
    }

    /// Opens the local drop-in `locales/` folder in the OS file manager.
    pub(crate) fn open_locales_folder(&self) {
        let dir = self.external_locales_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = open_folder_in_shell(&dir);
    }

    // =========================================================================
    // 7. VISUAL YEAR IN REVIEW (100% LOCAL RECAP STORY REPLAY)
    // =========================================================================

    /// Opens the 100% local Visual Year in Review (Recap) story replay view, automatically
    /// selecting the latest year with recorded history (or `AllTime` if none yet).
    pub(crate) fn open_year_recap(&self) {
        let years = self.db.with(|db| {
            db.borrow()
                .as_ref()
                .and_then(|store| store.available_recap_years().ok())
                .unwrap_or_default()
        });
        let initial_period = years
            .first()
            .copied()
            .map(RecapPeriod::Year)
            .unwrap_or(RecapPeriod::AllTime);
        self.recap_available_years.set(years);
        self.recap_period.set(initial_period);
        self.recompute_year_recap(initial_period);
        self.recap_slide_index.set(0);
        self.recap_auto_play.set(true);
        self.navigate(AppRoute::Recap);
        self.schedule_recap_auto_advance();
    }

    /// Changes the active Recap time period (`Year(2026)`, `Last30Days`, `AllTime`) and restarts
    /// the visual replay cleanly from Slide 1.
    pub(crate) fn set_recap_period(&self, period: RecapPeriod) {
        self.recap_period.set(period);
        self.recompute_year_recap(period);
        self.recap_slide_index.set(0);
        if self.recap_auto_play.get_untracked() {
            self.schedule_recap_auto_advance();
        }
    }

    /// Recomputes [`YearRecapSummary`] directly from local SQLite history and sessions.
    pub(crate) fn recompute_year_recap(&self, period: RecapPeriod) {
        let now = unix_now();
        let summary = self.db.with(|db| {
            db.borrow()
                .as_ref()
                .and_then(|store| store.compute_year_recap(period, now).ok())
                .unwrap_or_else(|| YearRecapSummary {
                    period,
                    period_label: period.display_label(),
                    ..YearRecapSummary::default()
                })
        });
        self.recap_summary.set(summary);
    }

    /// Advances to the next Year in Review story slide (wrapping back to Slide 0 on replay).
    pub(crate) fn recap_next_slide(&self) {
        let cur = self.recap_slide_index.get_untracked();
        let next = if cur + 1 < RECAP_SLIDE_COUNT {
            cur + 1
        } else {
            0
        };
        self.recap_slide_index.set(next);
        if self.recap_auto_play.get_untracked() {
            self.schedule_recap_auto_advance();
        }
    }

    /// Moves to the previous Year in Review story slide.
    pub(crate) fn recap_prev_slide(&self) {
        let cur = self.recap_slide_index.get_untracked();
        let prev = cur.saturating_sub(1);
        self.recap_slide_index.set(prev);
        if self.recap_auto_play.get_untracked() {
            self.schedule_recap_auto_advance();
        }
    }

    /// Jumps directly to a specific story slide (`0..RECAP_SLIDE_COUNT`).
    pub(crate) fn recap_jump_slide(&self, idx: usize) {
        self.recap_slide_index
            .set(idx.min(RECAP_SLIDE_COUNT.saturating_sub(1)));
        if self.recap_auto_play.get_untracked() {
            self.schedule_recap_auto_advance();
        }
    }

    /// Toggles automatic story slide progression in Year in Review.
    pub(crate) fn recap_toggle_autoplay(&self) {
        let next = !self.recap_auto_play.get_untracked();
        self.recap_auto_play.set(next);
        if next {
            self.schedule_recap_auto_advance();
        } else {
            self.recap_tick_gen.update(|g| *g = g.wrapping_add(1));
        }
    }

    /// Schedules the next story auto-advance tick (cancelled cleanly if user navigates or pauses).
    pub(crate) fn schedule_recap_auto_advance(&self) {
        let tick_gen = self.recap_tick_gen.get_untracked().wrapping_add(1);
        self.recap_tick_gen.set(tick_gen);
        let this = *self;
        self.root_owner.run(move || {
            drop(set_timeout(
                Duration::from_millis(RECAP_AUTO_ADVANCE_MS),
                move || {
                    if this.recap_tick_gen.get_untracked() != tick_gen {
                        return;
                    }
                    if !this.recap_auto_play.get_untracked()
                        || !matches!(this.current_route_untracked(), AppRoute::Recap)
                    {
                        return;
                    }
                    let cur = this.recap_slide_index.get_untracked();
                    if cur + 1 < RECAP_SLIDE_COUNT {
                        this.recap_slide_index.set(cur + 1);
                        this.schedule_recap_auto_advance();
                    } else {
                        // Stop cleanly on the final Summary Poster slide.
                        this.recap_auto_play.set(false);
                    }
                },
            ));
        });
    }

    /// Exports the local Year in Review summary poster as either a self-contained visual HTML
    /// poster or a Markdown digest.
    pub(crate) fn export_recap_poster(&self, as_html: bool) {
        if self.is_in_memory {
            return;
        }
        let summary = self.recap_summary.get_untracked();
        let slug = summary.period_label.to_ascii_lowercase().replace(' ', "-");
        let (ext, label, content) = if as_html {
            ("html", "HTML Poster", render_recap_html_poster(&summary))
        } else {
            ("md", "Markdown Summary", render_recap_markdown(&summary))
        };
        let filename = format!("ecclesia-tube-recap-{slug}.{ext}");
        let this = *self;
        self.spawn_on_root(async move {
            let Ok(Some(path)) = file_dialog()
                .title(format!("Export Year in Review ({label})"))
                .file_name(filename)
                .filter(FileFilter::new(label, [ext]))
                .save_file()
                .await
            else {
                return;
            };
            match std::fs::write(&path, content) {
                Ok(()) => {
                    this.status_toast.set(Some(format!(
                        "Exported Year in Review to {}",
                        path.display()
                    )));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Recap export failed: {err}")));
                }
            }
        });
    }

    /// Returns filtered and sorted local media items for the Local Media Workspace hub.
    #[must_use]
    pub(crate) fn filtered_local_media_items(&self) -> Vec<LocalMediaItem> {
        let filter = self.local_media_filter.get();
        let sort = self.local_media_sort.get();
        let query = self.local_media_search.get();
        let q = query.trim().to_ascii_lowercase();

        let mut list: Vec<LocalMediaItem> = self
            .local_media_items
            .get()
            .into_iter()
            .filter(|item| match filter {
                LocalMediaFilter::All | LocalMediaFilter::Folders => true,
                LocalMediaFilter::Video => item.media_kind == LocalMediaKind::Video,
                LocalMediaFilter::Music => item.media_kind == LocalMediaKind::Music,
                LocalMediaFilter::Audio => item.media_kind == LocalMediaKind::Audio,
                LocalMediaFilter::Favorites => item.is_favorite,
                LocalMediaFilter::Recent => item.last_played_unix.is_some() || item.play_count > 0,
            })
            .filter(|item| {
                if q.is_empty() {
                    return true;
                }
                item.title.to_ascii_lowercase().contains(&q)
                    || item.artist.to_ascii_lowercase().contains(&q)
                    || item.album.to_ascii_lowercase().contains(&q)
                    || item.extension.to_ascii_lowercase().contains(&q)
            })
            .collect();

        match sort {
            LocalMediaSort::Recent => {
                list.sort_by(|a, b| {
                    b.last_played_unix
                        .unwrap_or(0)
                        .cmp(&a.last_played_unix.unwrap_or(0))
                        .then_with(|| b.modified_unix.cmp(&a.modified_unix))
                });
            }
            LocalMediaSort::TitleAsc => {
                list.sort_by(|a, b| {
                    a.title
                        .to_ascii_lowercase()
                        .cmp(&b.title.to_ascii_lowercase())
                });
            }
            LocalMediaSort::SizeDesc => {
                list.sort_by_key(|item| std::cmp::Reverse(item.file_size_bytes));
            }
            LocalMediaSort::DurationDesc => {
                list.sort_by(|a, b| {
                    b.duration_secs
                        .unwrap_or(0)
                        .cmp(&a.duration_secs.unwrap_or(0))
                });
            }
            LocalMediaSort::MostPlayed => {
                list.sort_by_key(|item| std::cmp::Reverse(item.play_count));
            }
        }
        list
    }
}

/// Formats a byte count into a clean human-readable string (`KB`, `MB`, `GB`).
#[must_use]
pub(crate) fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn render_recap_markdown(s: &YearRecapSummary) -> String {
    let mut out = format!(
        "# Ecclesia Tube Year in Review ({})\n\n\
         - **Total Watch & Listen Time:** {}\n\
         - **Online Videos Watched:** {}\n\
         - **Local Media Plays:** {} ({})\n\
         - **Unique Creators / Artists:** {}\n\
         - **Active Days:** {} | **Longest Streak:** {} days\n\
         - **Peak Month:** {} ({})\n\
         - **Listener Persona:** {} (Peak Hour: {:02}:00 UTC)\n\n",
        s.period_label,
        format_recap_duration(s.total_watch_secs),
        s.total_videos_watched,
        s.total_local_media_plays,
        format_recap_duration(s.total_local_media_secs),
        s.unique_channels_count,
        s.active_days_count,
        s.longest_streak_days,
        s.peak_month_name,
        format_recap_duration(s.peak_month_secs),
        s.listening_persona,
        s.peak_hour_of_day,
    );
    if !s.top_channels.is_empty() {
        out.push_str("## Top Creators & Artists\n\n");
        for (idx, ch) in s.top_channels.iter().enumerate() {
            out.push_str(&format!(
                "{}. **{}** - {} ({} plays, {:.1}%)\n",
                idx + 1,
                ch.channel_name,
                format_recap_duration(ch.total_secs),
                ch.play_count,
                ch.share_percent
            ));
        }
        out.push('\n');
    }
    if !s.top_videos.is_empty() {
        out.push_str("## Top Videos & Local Tracks\n\n");
        for (idx, v) in s.top_videos.iter().enumerate() {
            out.push_str(&format!(
                "{}. **{}** ({}) - {} ({} plays)\n",
                idx + 1,
                v.title,
                v.creator_name,
                format_recap_duration(v.total_secs),
                v.play_count
            ));
        }
    }
    out
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_recap_html_poster(s: &YearRecapSummary) -> String {
    let mut channels_html = String::new();
    for (idx, ch) in s.top_channels.iter().enumerate() {
        channels_html.push_str(&format!(
            "<li><strong>#{}. {}</strong> <span>{} ({:.0}%)</span></li>",
            idx + 1,
            escape_html(&ch.channel_name),
            format_recap_duration(ch.total_secs),
            ch.share_percent
        ));
    }
    let mut videos_html = String::new();
    for (idx, v) in s.top_videos.iter().enumerate() {
        videos_html.push_str(&format!(
            "<li><strong>#{}. {}</strong> <span>{}</span></li>",
            idx + 1,
            escape_html(&v.title),
            format_recap_duration(v.total_secs)
        ));
    }
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>Ecclesia Tube Year in Review ({period})</title>
<style>
  body {{ margin:0; font-family:system-ui,-apple-system,Segoe UI,sans-serif; background:#090d16; color:#f8fafc; display:flex; justify-content:center; padding:32px; }}
  .poster {{ width:680px; border-radius:24px; padding:36px; background:linear-gradient(145deg,#111b33 0%,#1e1b4b 50%,#0f2a33 100%); box-shadow:0 24px 60px rgba(0,0,0,0.45); }}
  .badge {{ display:inline-block; padding:4px 12px; border-radius:999px; background:rgba(56,189,248,0.18); color:#7dd3fc; font-size:12px; font-weight:600; letter-spacing:0.06em; text-transform:uppercase; }}
  h1 {{ margin:12px 0 4px; font-size:36px; }}
  .hero {{ font-size:52px; font-weight:800; color:#38bdf8; margin:16px 0; }}
  .grid {{ display:grid; grid-template-columns:repeat(3,1fr); gap:12px; margin:20px 0; }}
  .stat {{ background:rgba(255,255,255,0.06); border:1px solid rgba(255,255,255,0.12); border-radius:14px; padding:14px; }}
  .stat b {{ display:block; font-size:22px; }}
  .stat span {{ font-size:12px; color:#cbd5e1; }}
  h2 {{ font-size:16px; margin:22px 0 10px; color:#a5b4fc; text-transform:uppercase; letter-spacing:0.06em; }}
  ol {{ list-style:none; padding:0; margin:0; display:flex; flex-direction:column; gap:8px; }}
  li {{ display:flex; justify-content:space-between; background:rgba(255,255,255,0.05); padding:10px 14px; border-radius:10px; font-size:14px; }}
  .foot {{ margin-top:24px; font-size:12px; color:#94a3b8; display:flex; justify-content:space-between; }}
</style>
</head>
<body>
  <div class="poster">
    <span class="badge">100% Private Local Recap</span>
    <h1>Ecclesia Tube {period}</h1>
    <div class="hero">{total_time}</div>
    <div class="grid">
      <div class="stat"><b>{videos}</b><span>Online Videos</span></div>
      <div class="stat"><b>{local_plays}</b><span>Local Media Plays</span></div>
      <div class="stat"><b>{streak} days</b><span>Longest Streak</span></div>
      <div class="stat"><b>{channels}</b><span>Creators & Artists</span></div>
      <div class="stat"><b>{peak_month}</b><span>Peak Month</span></div>
      <div class="stat"><b>{persona}</b><span>Listener Rhythm</span></div>
    </div>
    <h2>Top Creators & Artists</h2>
    <ol>{channels_html}</ol>
    <h2>Top Videos & Local Tracks</h2>
    <ol>{videos_html}</ol>
    <div class="foot"><span>Generated locally on device</span><span>Zero telemetry</span></div>
  </div>
</body>
</html>"#,
        period = escape_html(&s.period_label),
        total_time = format_recap_duration(s.total_watch_secs),
        videos = s.total_videos_watched,
        local_plays = s.total_local_media_plays,
        streak = s.longest_streak_days,
        channels = s.unique_channels_count,
        peak_month = escape_html(&s.peak_month_name),
        persona = escape_html(&s.listening_persona),
    )
}
