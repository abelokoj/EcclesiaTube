//! Full feature-parity `AppStore` actions wiring every Bucket 1, 2, and 3 workspace backend:
//! real `DownloadManager` transfers, Profile & nested Folder CRUD, SQLite v3 Study Notes &
//! Saved Searches, `ShortcutRegistry` + Vim Keymap dispatcher, Queue auto-advance & persistence,
//! `ContentFilterEngine` + Channel Overrides, `SponsorPlaybackTracker` (Prompt/Mute/Highlight/
//! Whitelist/Submit/Vote), DeArrow batch cards, Storyboard hover frames, Share/QR, Comments
//! pagination/replies, Live Chat, Channel extended tabs, Remote Playlists, Hashtags, Local
//! Playlist CRUD + Undo, multi-format Import/Export + Full ZIP Backup, Encrypted CRDT Sync,
//! Proxy/Instance probes, Packs install/uninstall, and opt-in Release Update Checker.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ecclesia_tube_core::{
    AbLoopRange, ChannelFilterOverride, ChannelId, ConflictPolicy, ContentFilterEngine,
    DeArrowBranding, DownloadId, DownloadKind, DownloadRecord, DownloadStatus,
    ExternalLinkHandling, FeedKind, FilterSurface, FolderId, HistoryEntry, KeyChord, MediaQuality,
    MediaSource, MuteMode, PackId, PlaybackState, PlaylistEntry, PlaylistId, PlaylistSummary,
    ProfileId, QueueInsertPosition, QueueLoopMode, QueueShuffleMode, SavedSearch, SearchResultItem,
    ShortcutAction, ShortcutPreset, ShortcutRegistry, SponsorVoteKind, StreamFormatMode,
    SubscriptionFolder, SyncSettings, SyncTransportKind, TabId, VideoFilterContext, VideoId,
    VideoSummary, ViewingMode, WatchQueue,
};
use ecclesia_tube_downloads::{
    DownloadEvent, DownloadManager, DownloadManagerConfig, DownloadRequest,
};
use ecclesia_tube_enrich::{
    SponsorDecision, SponsorSegmentSubmission, SponsorSubmissionAction, StoryboardFrame,
    active_chapter_index as enrich_active_chapter_index, next_chapter_start,
    previous_chapter_start,
};
use ecclesia_tube_extract::{
    ChannelExtendedTab, ExploreCategory, LiveChatMode, build_streaming_ureq_agent,
    build_ureq_agent, format_proxy_uri, probe_agent_connectivity,
};
use ecclesia_tube_packs::{
    BinarySearchPolicy, PackManager, UpdateCheckPolicy, UpdateCheckResult, UpdateChecker,
    parse_manifest_json,
};
use ecclesia_tube_platform::{
    DeepLinkTarget, encode_qr_svg_data_uri, open_folder_in_shell, open_url_in_browser,
    parse_deep_link,
};
use ecclesia_tube_player::select_media_streams_with_prefs;
use ecclesia_tube_store::{
    ALL_CHANNELS_PROFILE_ID, DuplicatePolicy, ExchangeFormat, FolderTreeNode,
    LOCAL_MEDIA_PROFILE_ID, StoredChannelOverride, WatchedRemovalPolicy,
};
use ecclesia_tube_sync::{
    LanPeerTransport, LocalFolderTransport, LogicalClock, SyncConfig, SyncCoordinator, SyncState,
    SyncTransport, SyncedSubscription, WebDavCredentials, WebDavTransport,
};
use nsh_core::file_dialog::FileFilter;
use nsh_core::prelude::*;

use crate::state::{
    AppRoute, AppStore, AutoplayNextCountdown, ChannelExtraTab, CommentsSort, DataExportKind,
    DownloadLiveTelemetry, EnhancementPopover, ExploreTab, FolderTreeRow, PlaylistDurationStats,
    PlaylistMergeSource, RemovedPlaylistItemUndo, SettingsCategory, SkippedSegmentToast,
    SponsorPromptState, WatchDrawerTab, make_pack_cards, unix_now,
};

fn startup_deep_link_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Records an initial CLI URL / `ecclesiatube://` deep link passed before the UI mounts.
pub(crate) fn set_startup_deep_link(url: String) {
    if let Ok(mut guard) = startup_deep_link_slot().lock() {
        *guard = Some(url);
    }
}

/// Consumes the pending startup deep link once after initial store hydration.
pub(crate) fn take_startup_deep_link() -> Option<String> {
    startup_deep_link_slot()
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
}

fn default_downloads_dir(custom: Option<&str>) -> PathBuf {
    if let Some(dir) = custom.map(str::trim).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home).join("Downloads").join("EcclesiaTube");
    }
    data_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("ecclesia-tube"))
        .join("downloads")
}

fn flatten_folder_tree(nodes: &[FolderTreeNode], depth: usize, out: &mut Vec<FolderTreeRow>) {
    for node in nodes {
        out.push(FolderTreeRow {
            folder: node.folder.clone(),
            depth,
        });
        flatten_folder_tree(&node.children, depth + 1, out);
    }
}

fn strip_tracking_params_from_url(raw: &str) -> String {
    let Some((base, query)) = raw.split_once('?') else {
        return raw.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
            !(key.starts_with("utm_")
                || matches!(key.as_str(), "si" | "pp" | "feature" | "fbclid" | "gclid"))
        })
        .collect();
    if kept.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{}", kept.join("&"))
    }
}

/// Extracts a canonical [`PlaylistId`] from a pasted YouTube playlist URL (`?list=PL...`) or raw
/// playlist identifier (`PL...`, `OLAK5uy_...`, `UU...`).
pub(crate) fn extract_playlist_id_from_input(raw: &str) -> Option<PlaylistId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(DeepLinkTarget::Playlist(pid)) = parse_deep_link(trimmed) {
        return Some(pid);
    }
    if let Some((_, query)) = trimmed.split_once('?') {
        for pair in query.split('&') {
            if let Some(val) = pair
                .strip_prefix("list=")
                .or_else(|| pair.strip_prefix("LIST="))
            {
                let cleaned = val.split('#').next().unwrap_or(val).trim();
                if let Ok(pid) = PlaylistId::try_new(cleaned) {
                    return Some(pid);
                }
            }
        }
    }
    if !trimmed.contains("://")
        && !trimmed.contains('/')
        && !trimmed.chars().any(char::is_whitespace)
        && trimmed.len() >= 6
    {
        return PlaylistId::try_new(trimmed).ok();
    }
    None
}

/// Parameters bundled for one channel continuation page fetch.
struct ChannelPageContinuation {
    router: Arc<ecclesia_tube_extract::ExtractionRouter>,
    cid: ChannelId,
    cname: String,
    tab: ChannelExtraTab,
    token: String,
    generation: u64,
    tab_gen: u64,
}

impl AppStore {
    // =========================================================================
    // 1. REAL OFFLINE DOWNLOAD MANAGER (DownloadManager + Live Progress/ETA)
    // =========================================================================

    /// Initializes the background [`DownloadManager`] worker pool and event pump.
    pub(crate) fn start_download_manager(&self) {
        if self.is_in_memory {
            return;
        }
        let already = self.download_manager.with(|cell| cell.borrow().is_some());
        if already {
            return;
        }
        let settings = self.settings.get_untracked();
        let packs_root = self.packs_dir.with(|d| d.clone());
        let proxy_url = format_proxy_uri(&settings.proxy, None);
        let Ok(agent) = build_streaming_ureq_agent(Some(&settings.proxy), None)
            .or_else(|_| build_streaming_ureq_agent(None, None))
        else {
            return;
        };
        let cfg = DownloadManagerConfig {
            max_concurrent: usize::from(settings.downloads.max_concurrent_downloads.clamp(1, 8)),
            packs_root,
            binary_policy: BinarySearchPolicy::PackFirstThenSystem,
            proxy_url,
        };
        let manager = DownloadManager::start(cfg, agent);
        let rx = manager.subscribe();
        self.download_manager.with(|cell| {
            *cell.borrow_mut() = Some(manager);
        });

        let this = *self;
        let rx_shared = Arc::new(Mutex::new(rx));
        self.spawn_on_root(async move {
            loop {
                let rx_bg = Arc::clone(&rx_shared);
                let next_ev = blocking(move || rx_bg.lock().ok().and_then(|r| r.recv().ok())).await;
                let Ok(Some(event)) = next_ev else {
                    break;
                };
                this.apply_download_event(event);
            }
        });
    }

    fn apply_download_event(&self, event: DownloadEvent) {
        let now = unix_now();
        let mut updated_rec: Option<DownloadRecord> = None;
        match event {
            DownloadEvent::Enqueued { record } => {
                self.downloads.update(|list| {
                    if let Some(existing) = list.iter_mut().find(|j| j.id == record.id) {
                        *existing = record.clone();
                    } else {
                        list.insert(0, record.clone());
                    }
                });
                updated_rec = Some(record);
            }
            DownloadEvent::Progress { progress } => {
                let key = progress.id.as_str().to_owned();
                self.download_telemetry.update(|map| {
                    map.insert(
                        key,
                        DownloadLiveTelemetry {
                            bytes_per_sec: progress.bytes_per_sec,
                            eta_secs: progress.eta_secs,
                        },
                    );
                });
                self.downloads.update(|list| {
                    if let Some(job) = list.iter_mut().find(|j| j.id == progress.id) {
                        job.status = progress.status;
                        job.bytes_downloaded = progress.bytes_downloaded;
                        if progress.total_bytes.is_some() {
                            job.total_bytes = progress.total_bytes;
                        }
                        updated_rec = Some(job.clone());
                    }
                });
            }
            DownloadEvent::Completed { record, .. } => {
                let title = record.title.clone();
                self.download_telemetry.update(|map| {
                    map.remove(record.id.as_str());
                });
                self.downloads.update(|list| {
                    if let Some(job) = list.iter_mut().find(|j| j.id == record.id) {
                        *job = record.clone();
                    } else {
                        list.insert(0, record.clone());
                    }
                });
                updated_rec = Some(record);
                self.status_toast
                    .set(Some(format!("Download completed: {title}")));
            }
            DownloadEvent::Paused {
                id,
                bytes_downloaded,
            } => {
                self.download_telemetry.update(|map| {
                    map.remove(id.as_str());
                });
                self.downloads.update(|list| {
                    if let Some(job) = list.iter_mut().find(|j| j.id == id) {
                        job.status = DownloadStatus::Paused;
                        job.bytes_downloaded = bytes_downloaded;
                        updated_rec = Some(job.clone());
                    }
                });
            }
            DownloadEvent::Cancelled { id } => {
                self.download_telemetry.update(|map| {
                    map.remove(id.as_str());
                });
                self.downloads.update(|list| {
                    if let Some(job) = list.iter_mut().find(|j| j.id == id) {
                        job.status = DownloadStatus::Cancelled;
                        updated_rec = Some(job.clone());
                    }
                });
            }
            DownloadEvent::Failed { id, error } => {
                self.download_telemetry.update(|map| {
                    map.remove(id.as_str());
                });
                self.downloads.update(|list| {
                    if let Some(job) = list.iter_mut().find(|j| j.id == id) {
                        job.status = DownloadStatus::Failed;
                        job.error_message = Some(error.clone());
                        updated_rec = Some(job.clone());
                    }
                });
                self.status_toast
                    .set(Some(format!("Download failed: {error}")));
            }
        }
        if let Some(ref rec) = updated_rec {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.upsert_download(rec, now);
                }
            });
        }
    }

    /// Resolves direct media streams (when available) and starts a real resumable background
    /// offline download through [`DownloadManager`].
    pub(crate) fn enqueue_download(
        &self,
        video: &VideoSummary,
        kind: DownloadKind,
        quality: MediaQuality,
    ) {
        let seq = self.alloc_seq();
        let Ok(id) = DownloadId::try_new(format!("dl-{}-{seq}", video.id.as_str())) else {
            return;
        };
        let dl_settings = self.settings.with_untracked(|s| s.downloads.clone());
        let output_dir = default_downloads_dir(dl_settings.default_output_dir.as_deref());
        let filename_template = (!dl_settings.filename_template.trim().is_empty())
            .then_some(format!("{}.{{ext}}", dl_settings.filename_template.trim()));

        if self.is_in_memory {
            let record = DownloadRecord {
                id,
                video_id: video.id.clone(),
                title: video.title.clone(),
                kind,
                quality,
                status: DownloadStatus::Queued,
                bytes_downloaded: 0,
                total_bytes: None,
                output_path: None,
                error_message: None,
            };
            self.downloads.update(|list| list.insert(0, record));
            self.status_toast
                .set(Some(format!("Queued download: {}", video.title)));
            return;
        }

        self.start_download_manager();
        let video_owned = video.clone();
        let cached_manifest = self
            .watch_manifest
            .get_untracked()
            .filter(|m| m.video_id == video.id);
        let router_opt = self.router_arc();
        let player_settings = self.settings.with_untracked(|s| s.player.clone());
        let this = *self;

        self.status_toast
            .set(Some(format!("Preparing download: {}", video.title)));

        self.spawn_on_root(async move {
            let manifest = match cached_manifest {
                Some(m) => Some(m),
                None => {
                    if let Some(router) = router_opt {
                        let vid_bg = video_owned.id.clone();
                        blocking(move || router.resolve_streams(&vid_bg).ok())
                            .await
                            .ok()
                            .flatten()
                    } else {
                        None
                    }
                }
            };

            let (stream_url, audio_url, caption_url) = if let Some(ref m) = manifest {
                let fmt_mode = match kind {
                    DownloadKind::AudioOnly => StreamFormatMode::AudioOnly,
                    DownloadKind::VideoAndAudio | DownloadKind::SubtitlesOnly => {
                        StreamFormatMode::AdaptiveDash
                    }
                };
                let sel = select_media_streams_with_prefs(
                    m,
                    quality,
                    fmt_mode,
                    player_settings.default_audio_language.as_deref(),
                    player_settings.enhancements.preferred_codec,
                    player_settings.enhancements.disable_high_framerate,
                );
                let primary = sel
                    .as_ref()
                    .filter(|s| !s.is_hls)
                    .map(|s| s.primary_url.to_owned());
                let separate_audio = sel
                    .as_ref()
                    .and_then(|s| s.separate_audio_url.map(str::to_owned));
                let cap = if dl_settings.embed_subtitles || kind == DownloadKind::SubtitlesOnly {
                    m.captions.first().map(|c| c.url.clone())
                } else {
                    None
                };
                (primary, separate_audio, cap)
            } else {
                (None, None, None)
            };

            let req = DownloadRequest {
                id,
                video_id: video_owned.id.clone(),
                title: video_owned.title.clone(),
                kind,
                quality,
                output_dir,
                channel_name: Some(video_owned.channel_name.clone()),
                stream_url,
                audio_url,
                caption_url,
                thumbnail_url: dl_settings
                    .embed_thumbnail
                    .then(|| video_owned.thumbnail_url.clone())
                    .flatten(),
                filename_template,
            };

            let enqueue_res = this.download_manager.with(|cell| {
                let guard = cell.borrow();
                guard
                    .as_ref()
                    .ok_or_else(|| "Download manager not running".to_owned())
                    .and_then(|mgr| mgr.enqueue(req).map_err(|e| e.to_string()))
            });
            if let Err(err) = enqueue_res {
                this.status_toast
                    .set(Some(format!("Download enqueue error: {err}")));
            }
        });
    }

    /// Toggles Pause / Resume on a live [`DownloadManager`] job.
    pub(crate) fn toggle_download_pause(&self, download_id: &DownloadId) {
        let cur_status = self
            .downloads
            .with_untracked(|list| list.iter().find(|j| j.id == *download_id).map(|j| j.status));
        let Some(status) = cur_status else {
            return;
        };
        if self.is_in_memory {
            self.downloads.update(|list| {
                if let Some(job) = list.iter_mut().find(|j| j.id == *download_id) {
                    job.status = match job.status {
                        DownloadStatus::Paused => DownloadStatus::Downloading,
                        DownloadStatus::Queued | DownloadStatus::Downloading => {
                            DownloadStatus::Paused
                        }
                        other => other,
                    };
                }
            });
            return;
        }
        let res = self.download_manager.with(|cell| {
            let guard = cell.borrow();
            let Some(mgr) = guard.as_ref() else {
                return Err("Download manager inactive".to_owned());
            };
            match status {
                DownloadStatus::Paused => mgr.resume(download_id).map_err(|e| e.to_string()),
                DownloadStatus::Queued | DownloadStatus::Downloading => {
                    mgr.pause(download_id).map_err(|e| e.to_string())
                }
                DownloadStatus::Failed | DownloadStatus::Cancelled => {
                    mgr.retry(download_id).map_err(|e| e.to_string())
                }
                _ => Ok(()),
            }
        });
        if let Err(err) = res {
            self.status_toast.set(Some(err));
        }
    }

    /// Cancels an active, queued, or paused download job and deletes `.part` staging files.
    pub(crate) fn cancel_download(&self, download_id: &DownloadId) {
        let _ = self
            .download_manager
            .with(|cell| cell.borrow().as_ref().map(|mgr| mgr.cancel(download_id)));
        self.downloads.update(|list| {
            if let Some(job) = list.iter_mut().find(|j| j.id == *download_id) {
                job.status = DownloadStatus::Cancelled;
            }
        });
    }

    /// Retries a failed or cancelled download job.
    pub(crate) fn retry_download(&self, download_id: &DownloadId) {
        let res = self.download_manager.with(|cell| {
            cell.borrow()
                .as_ref()
                .ok_or_else(|| "Download manager inactive".to_owned())
                .and_then(|mgr| mgr.retry(download_id).map_err(|e| e.to_string()))
        });
        if let Err(err) = res {
            self.status_toast.set(Some(format!("Retry failed: {err}")));
        }
    }

    /// Removes a download record from SQLite and optionally deletes its file on disk.
    pub(crate) fn delete_download(&self, download_id: &DownloadId, remove_file: bool) {
        let removed_path = self.downloads.with_untracked(|list| {
            list.iter()
                .find(|j| j.id == *download_id)
                .and_then(|j| j.output_path.clone())
        });
        if remove_file && let Some(path) = removed_path {
            let _ = std::fs::remove_file(path);
        }
        self.downloads
            .update(|list| list.retain(|j| j.id != *download_id));
        self.download_telemetry.update(|map| {
            map.remove(download_id.as_str());
        });
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.delete_download(download_id);
            }
        });
    }

    /// Opens the configured offline downloads directory in the OS file manager.
    pub(crate) fn open_downloads_folder(&self) {
        let custom = self
            .settings
            .with_untracked(|s| s.downloads.default_output_dir.clone());
        let dir = default_downloads_dir(custom.as_deref());
        let _ = std::fs::create_dir_all(&dir);
        if let Err(err) = open_folder_in_shell(&dir) {
            self.status_toast
                .set(Some(format!("Unable to open folder: {err}")));
        }
    }

    /// Plays a completed offline downloaded file directly in native `libmpv` with zero network I/O.
    pub(crate) fn play_offline_download(&self, record: &DownloadRecord) {
        let Some(ref path_str) = record.output_path else {
            self.status_toast
                .set(Some("Download has no output file on disk yet.".to_owned()));
            return;
        };
        let path = PathBuf::from(path_str);
        if !path.is_file() {
            self.status_toast
                .set(Some(format!("Offline file not found: {path_str}")));
            return;
        }
        let fallback_ch = ChannelId::try_new("UC0000000001").unwrap_or_else(|_| unreachable!());
        let details = ecclesia_tube_core::VideoDetails {
            summary: VideoSummary {
                id: record.video_id.clone(),
                title: record.title.clone(),
                channel_id: fallback_ch,
                channel_name: "Offline Archive".to_owned(),
                duration_secs: None,
                view_count: None,
                published_unix: None,
                thumbnail_url: None,
                kind: FeedKind::Videos,
                is_live: false,
                is_upcoming: false,
            },
            description: format!("Playing local offline file: {path_str}"),
            like_count: None,
            channel_verified: false,
            channel_avatar_url: None,
            chapters: Vec::new(),
            playability: ecclesia_tube_core::VideoPlayability::Playable,
            related: Vec::new(),
        };
        let audio_only = record.kind == DownloadKind::AudioOnly;
        self.audio_only.set(audio_only);
        self.watch_video.set(Some(details));
        self.watch_error.set(None);
        self.watch_loading.set(false);
        self.watch_transport_mode.set("offline libmpv".to_owned());
        self.navigate(AppRoute::Watch(record.video_id.clone()));

        if let Some(engine) = self.mpv_engine_arc() {
            let ps = self.settings.with_untracked(|s| s.player.clone());
            let looping = self.watch_looping.get_untracked();
            let this = *self;
            self.spawn_on_root(async move {
                let res =
                    blocking(move || engine.load_local_file(&path, 0.0, &ps, audio_only, looping))
                        .await;
                match res {
                    Ok(Ok(())) => {
                        this.playback.update(|s| s.state = PlaybackState::Playing);
                        this.sync_sleep_inhibitor();
                        this.schedule_telemetry_tick();
                    }
                    Ok(Err(err)) => {
                        this.watch_error
                            .set(Some(format!("Offline playback failed: {err}")));
                    }
                    Err(err) => {
                        this.watch_error
                            .set(Some(format!("Offline playback worker error: {err}")));
                    }
                }
            });
        }
    }

    // =========================================================================
    // 2. WORKSPACE PROFILES & NESTED FOLDERS CRUD
    // =========================================================================

    /// Switches the active workspace profile and reloads its scoped folders, subscriptions,
    /// folder memberships, and cached feeds immediately from SQLite.
    ///
    /// Automatically enters the dedicated Local Media hub when selecting a Local Media workspace
    /// and returns to Subscriptions when switching back to an Online workspace from Local Media.
    pub(crate) fn switch_profile(&self, profile_id: ProfileId) {
        if self.active_profile_id.get_untracked() == profile_id {
            return;
        }
        self.active_profile_id.set(profile_id.clone());
        self.selected_folder_id.set(None);
        if !self.is_in_memory {
            self.hydrate_from_sqlite();
        }
        let (name, is_local) = self.profiles.with_untracked(|list| {
            list.iter()
                .find(|p| p.id == profile_id)
                .map(|p| (p.name.clone(), p.is_local_media()))
                .unwrap_or_else(|| {
                    (
                        profile_id.as_str().to_owned(),
                        profile_id.as_str() == LOCAL_MEDIA_PROFILE_ID,
                    )
                })
        });
        let cur_route = self.current_route_untracked();
        if is_local && !matches!(cur_route, AppRoute::Watch(_) | AppRoute::LocalMedia) {
            self.navigate(AppRoute::LocalMedia);
        } else if !is_local && matches!(cur_route, AppRoute::LocalMedia) {
            self.navigate(AppRoute::Subscriptions);
        }
        self.status_toast
            .set(Some(format!("Switched workspace to {name}")));
    }

    /// Renames a local workspace profile in SQLite and reactive state.
    pub(crate) fn rename_profile(&self, profile_id: &ProfileId, new_name: String) {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut updated = None;
        self.profiles.update(|list| {
            if let Some(p) = list.iter_mut().find(|p| &p.id == profile_id) {
                p.name = trimmed.to_owned();
                updated = Some(p.clone());
            }
        });
        if let Some(ref prof) = updated {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.update_profile(prof);
                }
            });
        }
    }

    /// Updates a workspace profile's `#RRGGBB` badge color dot.
    pub(crate) fn set_profile_color(&self, profile_id: &ProfileId, badge_hex: String) {
        let mut updated = None;
        self.profiles.update(|list| {
            if let Some(p) = list.iter_mut().find(|p| &p.id == profile_id) {
                p.badge_color_hex = badge_hex.clone();
                updated = Some(p.clone());
            }
        });
        if let Some(ref prof) = updated {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.update_profile(prof);
                }
            });
        }
    }

    /// Deletes a custom profile (rejecting `All Channels` and `Local Media`), falling back to `All Channels`.
    pub(crate) fn delete_profile(&self, profile_id: &ProfileId) {
        if profile_id.as_str() == ALL_CHANNELS_PROFILE_ID {
            self.status_toast
                .set(Some("All Channels workspace cannot be deleted.".to_owned()));
            return;
        }
        if profile_id.as_str() == LOCAL_MEDIA_PROFILE_ID {
            self.status_toast
                .set(Some("Local Media workspace cannot be deleted.".to_owned()));
            return;
        }
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.delete_profile(profile_id);
            }
        });
        self.profiles
            .update(|list| list.retain(|p| &p.id != profile_id));
        if self.active_profile_id.get_untracked() == *profile_id
            && let Ok(all_id) = ProfileId::try_new(ALL_CHANNELS_PROFILE_ID)
        {
            self.switch_profile(all_id);
        }
    }

    /// Returns all subscription folders for the active profile flattened in nested tree order
    /// with indentation `depth`.
    #[must_use]
    pub(crate) fn folder_tree_rows(&self) -> Vec<FolderTreeRow> {
        let folders = self.folders.get();
        let pid = self.active_profile_id.get();
        let db_tree = self.db.with(|db| {
            db.borrow()
                .as_ref()
                .and_then(|store| store.list_folder_tree(&pid).ok())
        });
        if let Some(tree) = db_tree
            && !tree.is_empty()
        {
            let mut out = Vec::new();
            flatten_folder_tree(&tree, 0, &mut out);
            return out;
        }
        // Fallback in-memory hierarchy construction for tests.
        let mut by_parent: HashMap<Option<String>, Vec<SubscriptionFolder>> = HashMap::new();
        for f in folders {
            let key = f.parent_id.as_ref().map(|p| p.as_str().to_owned());
            by_parent.entry(key).or_default().push(f);
        }
        fn walk(
            parent: Option<&str>,
            depth: usize,
            map: &HashMap<Option<String>, Vec<SubscriptionFolder>>,
            out: &mut Vec<FolderTreeRow>,
        ) {
            if let Some(children) = map.get(&parent.map(str::to_owned)) {
                for child in children {
                    out.push(FolderTreeRow {
                        folder: child.clone(),
                        depth,
                    });
                    walk(Some(child.id.as_str()), depth + 1, map, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(None, 0, &by_parent, &mut out);
        out
    }

    /// Creates a nested folder under `parent_id` (`None` = root folder).
    pub(crate) fn create_subfolder(&self, parent_id: Option<FolderId>, name: String) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let seq = self.alloc_seq();
        let Ok(id) = FolderId::try_new(format!("folder-{seq}")) else {
            return;
        };
        let profile_id = self.active_profile_id.get_untracked();
        let sort_order = self.folders.with_untracked(Vec::len) as i32;
        let folder = SubscriptionFolder {
            id,
            profile_id,
            parent_id,
            name: trimmed.to_owned(),
            sort_order,
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.create_folder(&folder);
            }
        });
        self.folders.update(|list| list.push(folder));
    }

    /// Renames a subscription folder.
    pub(crate) fn rename_folder(&self, folder_id: &FolderId, name: String) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut updated = None;
        self.folders.update(|list| {
            if let Some(f) = list.iter_mut().find(|f| &f.id == folder_id) {
                f.name = trimmed.to_owned();
                updated = Some(f.clone());
            }
        });
        if let Some(ref f) = updated {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.update_folder(f);
                }
            });
        }
    }

    /// Moves a folder under a new parent (enforcing cycle prevention in SQLite).
    pub(crate) fn reparent_folder(&self, folder_id: &FolderId, new_parent: Option<FolderId>) {
        let existing = self
            .folders
            .with_untracked(|list| list.iter().find(|f| &f.id == folder_id).cloned());
        let Some(mut folder) = existing else {
            return;
        };
        folder.parent_id = new_parent;
        let res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store.update_folder(&folder).map_err(|e| e.to_string()),
            None => Ok(()),
        });
        match res {
            Ok(()) => {
                self.folders.update(|list| {
                    if let Some(f) = list.iter_mut().find(|f| &f.id == folder_id) {
                        f.parent_id = folder.parent_id.clone();
                    }
                });
            }
            Err(err) => {
                self.status_toast
                    .set(Some(format!("Folder move rejected: {err}")));
            }
        }
    }

    /// Deletes a subscription folder and reloads active profile folders.
    pub(crate) fn delete_folder(&self, folder_id: &FolderId) {
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.delete_folder(folder_id);
            }
        });
        if self.selected_folder_id.get_untracked().as_ref() == Some(folder_id) {
            self.selected_folder_id.set(None);
        }
        self.folders.update(|list| {
            list.retain(|f| &f.id != folder_id && f.parent_id.as_ref() != Some(folder_id))
        });
    }

    /// Assigns a subscribed channel to `folder_id` (supports multi-folder membership).
    pub(crate) fn assign_channel_to_folder(&self, channel_id: &ChannelId, folder_id: &FolderId) {
        let profile_id = self.active_profile_id.get_untracked();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.assign_channel_to_folder(&profile_id, channel_id, folder_id);
            }
        });
        self.channel_folder_memberships.update(|map| {
            let list = map.entry(channel_id.as_str().to_owned()).or_default();
            if !list.contains(folder_id) {
                list.push(folder_id.clone());
            }
        });
        self.subscriptions.update(|subs| {
            if let Some(sub) = subs.iter_mut().find(|s| &s.channel_id == channel_id)
                && sub.folder_id.is_none()
            {
                sub.folder_id = Some(folder_id.clone());
            }
        });
    }

    /// Removes a subscribed channel from `folder_id` without unsubscribing.
    pub(crate) fn remove_channel_from_folder(&self, channel_id: &ChannelId, folder_id: &FolderId) {
        let profile_id = self.active_profile_id.get_untracked();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.remove_channel_from_folder(&profile_id, channel_id, folder_id);
            }
        });
        self.channel_folder_memberships.update(|map| {
            if let Some(list) = map.get_mut(channel_id.as_str()) {
                list.retain(|f| f != folder_id);
            }
        });
    }

    // =========================================================================
    // 3. STUDY NOTES v3 & SAVED SEARCHES
    // =========================================================================

    /// Updates an existing timestamped study note's body text in SQLite v3 and reactive state.
    pub(crate) fn update_study_note(&self, note_id: &str, new_body: String) {
        let trimmed = new_body.trim();
        if trimmed.is_empty() {
            return;
        }
        let now = unix_now();
        let mut updated_note = None;
        self.study_notes.update(|notes| {
            if let Some(note) = notes.iter_mut().find(|n| n.id == note_id) {
                note.body = trimmed.to_owned();
                note.updated_at_unix = now;
                updated_note = Some(note.clone());
            }
        });
        if let Some(ref note) = updated_note {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.upsert_study_note(note);
                }
            });
            self.status_toast
                .set(Some("Study note updated.".to_owned()));
        }
    }

    /// Deletes a persisted study note by ID.
    pub(crate) fn delete_study_note(&self, note_id: &str) {
        self.study_notes
            .update(|notes| notes.retain(|n| n.id != note_id));
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.delete_study_note(note_id);
            }
        });
    }

    /// Exports study notes for the active video (or all videos if none open) as Markdown to a
    /// user-chosen `.md` file and copies it to clipboard.
    pub(crate) fn export_study_notes_markdown(&self) {
        let active_vid = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()));
        let md_res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .export_study_notes_markdown(active_vid.as_ref())
                .map_err(|e| e.to_string()),
            None => Err("sqlite store unavailable".to_owned()),
        });
        let md = match md_res {
            Ok(text) => text,
            Err(err) => {
                self.notes_export_status
                    .set(Some(format!("Export failed: {err}")));
                return;
            }
        };
        drop(set_clipboard_text(md.clone()));
        if self.is_in_memory {
            self.notes_export_status
                .set(Some("Study notes exported to Markdown.".to_owned()));
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let suggested = match active_vid {
                Some(ref vid) => format!("study-notes-{}.md", vid.as_str()),
                None => "ecclesia-tube-study-notes.md".to_owned(),
            };
            if let Ok(Some(path)) = file_dialog()
                .title("Export Study Notes as Markdown")
                .file_name(suggested)
                .filter(FileFilter::new("Markdown", ["md"]))
                .save_file()
                .await
            {
                let res = blocking(move || std::fs::write(&path, md).map(|_| path)).await;
                match res {
                    Ok(Ok(saved)) => {
                        this.notes_export_status
                            .set(Some(format!("Saved Markdown to {}", saved.display())));
                    }
                    Ok(Err(err)) => {
                        this.notes_export_status
                            .set(Some(format!("Write failed: {err}")));
                    }
                    Err(err) => {
                        this.notes_export_status
                            .set(Some(format!("Worker error: {err}")));
                    }
                }
            } else {
                this.notes_export_status
                    .set(Some("Study notes Markdown copied to clipboard.".to_owned()));
            }
        });
    }

    /// Saves the current omnibar query + active [`SearchFilters`] into SQLite v3 `saved_searches`.
    pub(crate) fn save_current_search(&self) {
        let query = self.omnibar_text.get_untracked();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return;
        }
        let filters = self.search_filters.get_untracked();
        let now = unix_now();
        let seq = self.alloc_seq();
        let saved = SavedSearch {
            id: format!("saved-search-{now}-{seq}"),
            label: trimmed.to_owned(),
            query: trimmed.to_owned(),
            filters,
            created_at_unix: now,
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.save_search(&saved);
            }
        });
        self.saved_searches.update(|list| {
            list.retain(|s| !s.query.eq_ignore_ascii_case(trimmed));
            list.insert(0, saved);
        });
        self.status_toast
            .set(Some(format!("Saved search preset: {trimmed}")));
    }

    /// Restores a saved search preset's query + structured filters and runs it immediately.
    pub(crate) fn run_saved_search(&self, saved_id: &str) {
        let found = self
            .saved_searches
            .with_untracked(|list| list.iter().find(|s| s.id == saved_id).cloned());
        let Some(saved) = found else {
            return;
        };
        self.omnibar_text.set(saved.query.clone());
        self.search_filters.set(saved.filters);
        self.execute_search(&saved.query);
    }

    /// Deletes a saved search preset by ID.
    pub(crate) fn delete_saved_search(&self, saved_id: &str) {
        self.saved_searches
            .update(|list| list.retain(|s| s.id != saved_id));
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.delete_saved_search(saved_id);
            }
        });
    }

    // =========================================================================
    // 4. KEYBOARD SHORTCUT REGISTRY & FULL DISPATCHER
    // =========================================================================

    /// Executes any remappable [`ShortcutAction`] from the keyboard listener or cheat-sheet.
    pub(crate) fn dispatch_shortcut_action(&self, action: ShortcutAction) {
        let on_watch = matches!(self.current_route_untracked(), AppRoute::Watch(_));
        let skip_step = f64::from(
            self.settings
                .with_untracked(|s| s.player.skip_interval_secs.clamp(1, 60)),
        );
        match action {
            ShortcutAction::PlayPause | ShortcutAction::PlayPauseAlt => {
                if on_watch {
                    self.toggle_play_pause();
                }
            }
            ShortcutAction::SeekBackward => {
                if on_watch {
                    self.seek_by(-skip_step);
                }
            }
            ShortcutAction::SeekForward => {
                if on_watch {
                    self.seek_by(skip_step);
                }
            }
            ShortcutAction::SeekBackwardLong => {
                if on_watch {
                    self.seek_by(-(skip_step * 2.0));
                }
            }
            ShortcutAction::SeekForwardLong => {
                if on_watch {
                    self.seek_by(skip_step * 2.0);
                }
            }
            ShortcutAction::PrevChapter => self.jump_to_prev_chapter(),
            ShortcutAction::NextChapter => self.jump_to_next_chapter(),
            ShortcutAction::SpeedDown => {
                let step = self
                    .settings
                    .with_untracked(|s| s.player.playback_rate_step.clamp(0.05, 1.0));
                let cur = self.playback.with_untracked(|p| p.playback_rate);
                self.set_playback_rate(cur - step);
            }
            ShortcutAction::SpeedUp => {
                let step = self
                    .settings
                    .with_untracked(|s| s.player.playback_rate_step.clamp(0.05, 1.0));
                let cur = self.playback.with_untracked(|p| p.playback_rate);
                self.set_playback_rate(cur + step);
            }
            ShortcutAction::SpeedReset => self.set_playback_rate(1.0),
            ShortcutAction::VolumeUp => {
                let cur = self.playback.with_untracked(|p| p.volume);
                let next = (cur + 0.05).clamp(0.0, 1.0);
                self.set_volume(next);
                self.show_osd(format!("Volume {:.0}%", next * 100.0));
            }
            ShortcutAction::VolumeDown => {
                let cur = self.playback.with_untracked(|p| p.volume);
                let next = (cur - 0.05).clamp(0.0, 1.0);
                self.set_volume(next);
                self.show_osd(format!("Volume {:.0}%", next * 100.0));
            }
            ShortcutAction::ToggleMute => self.toggle_mute(),
            ShortcutAction::ToggleCaptions => self.toggle_captions(),
            ShortcutAction::CaptionSizeUp => {
                self.update_settings(|s| {
                    s.player.caption_font_scale_percent =
                        (s.player.caption_font_scale_percent + 15).clamp(50, 300);
                });
            }
            ShortcutAction::CaptionSizeDown => {
                self.update_settings(|s| {
                    s.player.caption_font_scale_percent = s
                        .player
                        .caption_font_scale_percent
                        .saturating_sub(15)
                        .clamp(50, 300);
                });
            }
            ShortcutAction::ToggleFullscreen => {
                if on_watch {
                    self.toggle_fullscreen();
                }
            }
            ShortcutAction::ToggleFullWindow => {
                if on_watch {
                    self.viewing_mode.update(|m| {
                        *m = if matches!(*m, ViewingMode::FullWindow) {
                            ViewingMode::Standard
                        } else {
                            ViewingMode::FullWindow
                        };
                    });
                }
            }
            ShortcutAction::ExitOverlay => {
                if self.command_palette_open.get_untracked() {
                    self.command_palette_open.set(false);
                } else if self.shortcuts_modal_open.get_untracked() {
                    self.shortcuts_modal_open.set(false);
                } else if self.playlist_picker_video.with_untracked(Option::is_some) {
                    self.playlist_picker_video.set(None);
                } else if self.playlist_merge_source.with_untracked(Option::is_some) {
                    self.playlist_merge_source.set(None);
                } else if self.is_fullscreen_untracked() {
                    self.exit_fullscreen();
                } else if self.active_enhancement_popover.get_untracked()
                    != EnhancementPopover::None
                {
                    self.active_enhancement_popover
                        .set(EnhancementPopover::None);
                } else if self
                    .settings
                    .with_untracked(|s| s.player.enhancements.cinema.enabled)
                {
                    self.toggle_cinema_dimming();
                } else {
                    self.tab_list_open.set(false);
                    self.profile_menu_open.set(false);
                    self.search_suggestions_open.set(false);
                }
            }
            ShortcutAction::ToggleTheatre => {
                if on_watch {
                    self.viewing_mode.update(|m| {
                        *m = if matches!(*m, ViewingMode::Theatre) {
                            ViewingMode::Standard
                        } else {
                            ViewingMode::Theatre
                        };
                    });
                }
            }
            ShortcutAction::ToggleMiniPlayer => self.toggle_mini_player(),
            ShortcutAction::TogglePip => self.pip_window_open.update(|v| *v = !*v),
            ShortcutAction::SeekStart => {
                if on_watch {
                    self.seek_to(0.0);
                }
            }
            ShortcutAction::SeekEnd => {
                if on_watch && let Some(dur) = self.playback_duration_secs.get_untracked() {
                    self.seek_to((dur - 1.0).max(0.0));
                }
            }
            ShortcutAction::SeekPercent10 => self.seek_percent(0.10),
            ShortcutAction::SeekPercent20 => self.seek_percent(0.20),
            ShortcutAction::SeekPercent30 => self.seek_percent(0.30),
            ShortcutAction::SeekPercent40 => self.seek_percent(0.40),
            ShortcutAction::SeekPercent50 => self.seek_percent(0.50),
            ShortcutAction::SeekPercent60 => self.seek_percent(0.60),
            ShortcutAction::SeekPercent70 => self.seek_percent(0.70),
            ShortcutAction::SeekPercent80 => self.seek_percent(0.80),
            ShortcutAction::SeekPercent90 => self.seek_percent(0.90),
            ShortcutAction::PrevFrame => self.step_frame(-1),
            ShortcutAction::NextFrame => self.step_frame(1),
            ShortcutAction::ToggleStatsForNerds => self.toggle_stats_for_nerds(),
            ShortcutAction::TakeScreenshot | ShortcutAction::CaptureScreenshot => {
                self.capture_screenshot();
            }
            ShortcutAction::NextVideo => self.play_next_in_queue(),
            ShortcutAction::PrevVideo => self.play_previous_video(),
            ShortcutAction::SetAbLoopStart => self.set_ab_loop_point_a(),
            ShortcutAction::SetAbLoopEnd => self.set_ab_loop_point_b(),
            ShortcutAction::ClearAbLoop => self.clear_ab_loop(),
            ShortcutAction::ToggleTranscript => {
                self.context_drawer_open.set(true);
                self.context_drawer_tab.set(WatchDrawerTab::Transcript);
            }
            ShortcutAction::SponsorBlockUnskip => self.unskip_last_segment(),
            ShortcutAction::ToggleCinemaDimming => self.toggle_cinema_dimming(),
            ShortcutAction::ToggleVolumeBoost => self.toggle_volume_boost(),
            ShortcutAction::ToggleVideoFilters => self.toggle_video_filters(),
            ShortcutAction::ToggleLoopVideo => self.toggle_loop_video(),
            ShortcutAction::FlipVideoHorizontal => self.flip_video_horizontal(),
            ShortcutAction::RotateVideo90 => self.rotate_video_90(),
            ShortcutAction::SpeedIncrementFine => self.adjust_speed_fine(1),
            ShortcutAction::SpeedDecrementFine => self.adjust_speed_fine(-1),
            ShortcutAction::OpenCommandPalette => {
                self.command_palette_open.update(|open| *open = !*open);
            }
            ShortcutAction::FocusSearch | ShortcutAction::FindInPage => {
                self.omnibar_input_ref.focus();
            }
            ShortcutAction::ShowShortcutsHelp => {
                self.shortcuts_modal_open.update(|open| *open = !*open);
            }
            ShortcutAction::NavigateBack => self.go_back(),
            ShortcutAction::NavigateForward => self.go_forward(),
            ShortcutAction::RefreshFeed => self.refresh_feeds(),
            ShortcutAction::OpenSettings => self.open_settings(SettingsCategory::Appearance),
            ShortcutAction::OpenHistory => self.navigate(AppRoute::History),
            ShortcutAction::ToggleQueueDrawer => {
                if on_watch {
                    self.context_drawer_open.set(true);
                    self.context_drawer_tab.set(WatchDrawerTab::Queue);
                } else {
                    self.navigate(AppRoute::Queue);
                }
            }
            ShortcutAction::NewTab => self.open_tab(AppRoute::Subscriptions, None, true),
            ShortcutAction::CloseTab => {
                let id = self.active_tab_id.get_untracked();
                self.close_tab(&id);
            }
            ShortcutAction::NextTab => self.cycle_tab(true),
            ShortcutAction::PrevTab => self.cycle_tab(false),
            ShortcutAction::ReopenClosedTab => self.reopen_closed_tab(),
            ShortcutAction::ZoomIn => {
                if self.is_grid_zoom_route() {
                    self.adjust_grid_zoom(10);
                } else {
                    self.adjust_ui_scale(10);
                }
            }
            ShortcutAction::ZoomOut => {
                if self.is_grid_zoom_route() {
                    self.adjust_grid_zoom(-10);
                } else {
                    self.adjust_ui_scale(-10);
                }
            }
            ShortcutAction::ZoomReset => {
                if self.is_grid_zoom_route() {
                    self.reset_grid_zoom();
                } else {
                    self.reset_ui_scale();
                }
            }
            ShortcutAction::MarkWatched => {
                if let Some(vid) = self.watch_video.get_untracked() {
                    self.toggle_video_watched(&vid.summary);
                }
            }
            ShortcutAction::ListMoveDown
            | ShortcutAction::ListMoveUp
            | ShortcutAction::ListOpenSelected
            | ShortcutAction::ListTop
            | ShortcutAction::ListBottom => {
                self.show_osd("Vim list navigation active");
            }
        }
    }

    fn seek_percent(&self, ratio: f64) {
        if !matches!(self.current_route_untracked(), AppRoute::Watch(_)) {
            return;
        }
        if let Some(dur) = self.playback_duration_secs.get_untracked()
            && dur > 0.0
        {
            self.seek_to(dur * ratio.clamp(0.0, 1.0));
        }
    }

    /// Switches between [`ShortcutPreset::DefaultDesktop`] and [`ShortcutPreset::VimNavigation`].
    pub(crate) fn set_shortcut_preset(&self, preset: ShortcutPreset) {
        let mut reg = ShortcutRegistry::from_preset(preset);
        let (custom, unbound) = self.settings.with_untracked(|s| {
            (
                s.shortcuts.custom_bindings.clone(),
                s.shortcuts.unbound_actions.clone(),
            )
        });
        reg.apply_overrides(&custom, &unbound);
        let conflicts = reg.detect_conflicts();
        self.shortcut_registry.with(|cell| *cell.borrow_mut() = reg);
        self.shortcut_conflicts.set(conflicts);
        self.vim_shortcuts_enabled
            .set(preset == ShortcutPreset::VimNavigation);
        self.update_settings(|s| s.shortcuts.preset = preset);
        self.status_toast.set(Some(match preset {
            ShortcutPreset::DefaultDesktop => "Shortcut preset: Default Desktop".to_owned(),
            ShortcutPreset::VimNavigation => "Shortcut preset: Vim Keymap (h/j/k/l, /)".to_owned(),
        }));
    }

    /// Rebinds `action` to a parsed `KeyChord` string (for example `"Ctrl+Shift+P"`), saving
    /// overrides to `AppSettings` and updating live conflict detection.
    pub(crate) fn rebind_shortcut(&self, action: ShortcutAction, chord_str: &str) {
        let Ok(chord) = KeyChord::from_str(chord_str) else {
            self.status_toast
                .set(Some(format!("Invalid key chord: `{chord_str}`")));
            return;
        };
        let (custom, unbound, conflicts) = self.shortcut_registry.with(|cell| {
            let mut reg = cell.borrow_mut();
            let _ = reg.bind(action, chord, ConflictPolicy::ReassignAndUnbindExisting);
            let (c, u) = reg.to_overrides();
            (c, u, reg.detect_conflicts())
        });
        self.shortcut_conflicts.set(conflicts);
        self.update_settings(|s| {
            s.shortcuts.custom_bindings = custom;
            s.shortcuts.unbound_actions = unbound;
        });
    }

    /// Explicitly unbinds `action`.
    pub(crate) fn unbind_shortcut(&self, action: ShortcutAction) {
        let (custom, unbound, conflicts) = self.shortcut_registry.with(|cell| {
            let mut reg = cell.borrow_mut();
            reg.unbind(action);
            let (c, u) = reg.to_overrides();
            (c, u, reg.detect_conflicts())
        });
        self.shortcut_conflicts.set(conflicts);
        self.update_settings(|s| {
            s.shortcuts.custom_bindings = custom;
            s.shortcuts.unbound_actions = unbound;
        });
    }

    /// Resets a single shortcut action back to its active preset default.
    pub(crate) fn reset_shortcut(&self, action: ShortcutAction) {
        let (custom, unbound, conflicts) = self.shortcut_registry.with(|cell| {
            let mut reg = cell.borrow_mut();
            reg.reset_action(action);
            let (c, u) = reg.to_overrides();
            (c, u, reg.detect_conflicts())
        });
        self.shortcut_conflicts.set(conflicts);
        self.update_settings(|s| {
            s.shortcuts.custom_bindings = custom;
            s.shortcuts.unbound_actions = unbound;
        });
    }

    /// Resets all keyboard shortcuts back to active preset defaults.
    pub(crate) fn reset_all_shortcuts(&self) {
        let (custom, unbound, conflicts) = self.shortcut_registry.with(|cell| {
            let mut reg = cell.borrow_mut();
            reg.reset_all();
            let (c, u) = reg.to_overrides();
            (c, u, reg.detect_conflicts())
        });
        self.shortcut_conflicts.set(conflicts);
        self.update_settings(|s| {
            s.shortcuts.custom_bindings = custom;
            s.shortcuts.unbound_actions = unbound;
        });
        self.status_toast
            .set(Some("Keyboard shortcuts reset to defaults.".to_owned()));
    }

    /// Returns all remappable actions paired with their active [`KeyChord`] (if bound).
    #[must_use]
    pub(crate) fn shortcut_bindings(&self) -> Vec<(ShortcutAction, Option<KeyChord>)> {
        // Subscribe to settings changes so cheat-sheets and Settings UI re-render live.
        let _ = self.settings.with(|s| {
            (
                s.shortcuts.preset,
                s.shortcuts.custom_bindings.len(),
                s.shortcuts.unbound_actions.len(),
            )
        });
        self.shortcut_registry
            .with(|cell| cell.borrow().all_bindings())
    }

    // =========================================================================
    // 5. QUEUE AUTO-ADVANCE, PLAY NEXT/PREV & SESSION PERSISTENCE
    // =========================================================================

    /// Called when native playback reaches EOF (`PlaybackState::Ended`): starts the configured
    /// Autoplay Next countdown or advances immediately to the next queued/recommended video.
    pub(crate) fn on_playback_ended(&self) {
        if self.watch_looping.get_untracked() {
            return;
        }
        let next_video = self.resolve_next_video_candidate();
        let Some(candidate) = next_video else {
            return;
        };
        let countdown = self
            .settings
            .with_untracked(|s| s.player.autoplay_countdown_secs);
        if countdown == 0 {
            self.advance_to_video(candidate);
            return;
        }
        let gen_id = self.autoplay_countdown_gen.get_untracked().wrapping_add(1);
        self.autoplay_countdown_gen.set(gen_id);
        self.autoplay_next_countdown
            .set(Some(AutoplayNextCountdown {
                next_video: candidate.clone(),
                seconds_remaining: countdown,
            }));
        let this = *self;
        self.spawn_on_root(async move {
            let mut rem = countdown;
            while rem > 0 {
                timer(Duration::from_secs(1)).await;
                if this.autoplay_countdown_gen.get_untracked() != gen_id {
                    return;
                }
                rem -= 1;
                if rem == 0 {
                    this.autoplay_next_countdown.set(None);
                    this.advance_to_video(candidate);
                    return;
                }
                this.autoplay_next_countdown
                    .set(Some(AutoplayNextCountdown {
                        next_video: candidate.clone(),
                        seconds_remaining: rem,
                    }));
            }
        });
    }

    /// Cancels an active Autoplay Next countdown banner.
    pub(crate) fn cancel_autoplay_next(&self) {
        self.autoplay_countdown_gen
            .update(|g| *g = g.wrapping_add(1));
        self.autoplay_next_countdown.set(None);
    }

    fn resolve_next_video_candidate(&self) -> Option<VideoSummary> {
        let autoplay_queue = self.settings.with_untracked(|s| s.player.autoplay_queue);
        let autoplay_up_next = self
            .settings
            .with_untracked(|s| s.player.play_next_video_automatically);
        if autoplay_queue {
            let queue = self.watch_queue.get_untracked();
            if !queue.is_empty() {
                let current_id = self
                    .watch_video
                    .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()));
                if let Some(ref cur) = current_id
                    && let Some(idx) = queue.iter().position(|v| &v.id == cur)
                {
                    if idx + 1 < queue.len() {
                        return Some(queue[idx + 1].clone());
                    }
                    if self.queue_loop.get_untracked() {
                        return queue.first().cloned();
                    }
                } else {
                    return queue.first().cloned();
                }
            }
        }
        if autoplay_up_next {
            return self
                .watch_video
                .with_untracked(|v| v.as_ref().and_then(|d| d.related.first().cloned()));
        }
        None
    }

    fn advance_to_video(&self, next: VideoSummary) {
        self.open_watch(next);
    }

    /// Immediately jumps to the next video in Watch Queue or Up Next (`Shift+N`).
    pub(crate) fn play_next_in_queue(&self) {
        self.cancel_autoplay_next();
        let queue = self.watch_queue.get_untracked();
        if !queue.is_empty() {
            let current_id = self
                .watch_video
                .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()));
            let next = if let Some(ref cur) = current_id
                && let Some(idx) = queue.iter().position(|v| &v.id == cur)
            {
                if idx + 1 < queue.len() {
                    Some(queue[idx + 1].clone())
                } else if self.queue_loop.get_untracked() {
                    queue.first().cloned()
                } else {
                    None
                }
            } else {
                queue.first().cloned()
            };
            if let Some(video) = next {
                self.open_watch(video);
                return;
            }
        }
        if let Some(rel) = self
            .watch_video
            .with_untracked(|v| v.as_ref().and_then(|d| d.related.first().cloned()))
        {
            self.open_watch(rel);
            return;
        }
        self.show_osd("End of Watch Queue");
    }

    /// Plays the previous video from Watch Queue or session history stack (`Shift+P`).
    pub(crate) fn play_previous_video(&self) {
        self.cancel_autoplay_next();
        let mut popped = None;
        self.watch_history_stack.update(|stack| {
            popped = stack.pop();
        });
        if let Some(prev) = popped {
            self.open_watch(prev);
            return;
        }
        let queue = self.watch_queue.get_untracked();
        if let Some(cur) = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()))
            && let Some(idx) = queue.iter().position(|v| v.id == cur)
            && idx > 0
        {
            self.open_watch(queue[idx - 1].clone());
            return;
        }
        self.show_osd("No previous video");
    }

    /// Inserts `video` immediately after the currently playing item in Watch Queue ("Play Next").
    pub(crate) fn play_next_insert(&self, video: VideoSummary) {
        let title = video.title.clone();
        let current_id = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()));
        self.watch_queue.update(|q| {
            q.retain(|v| v.id != video.id);
            let insert_at = current_id
                .as_ref()
                .and_then(|cur| q.iter().position(|v| &v.id == cur))
                .map_or(0, |idx| idx + 1);
            q.insert(insert_at.min(q.len()), video);
        });
        self.persist_watch_queue();
        self.status_toast
            .set(Some(format!("Playing next: {title}")));
    }

    /// Toggles Watch Queue shuffle mode and persists queue state.
    pub(crate) fn set_queue_shuffle(&self, enabled: bool) {
        self.queue_shuffle.set(enabled);
        if enabled {
            let current_id = self
                .watch_video
                .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()));
            let seed = u64::try_from(unix_now().max(1)).unwrap_or(1);
            self.watch_queue.update(|q| {
                if q.len() <= 1 {
                    return;
                }
                let start = if let Some(ref cur) = current_id
                    && let Some(pos) = q.iter().position(|v| &v.id == cur)
                {
                    q.swap(0, pos);
                    1
                } else {
                    0
                };
                let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
                for i in (start + 1..q.len()).rev() {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    let j = start + ((state as usize) % (i - start + 1));
                    q.swap(i, j);
                }
            });
        }
        self.persist_watch_queue();
    }

    /// Toggles Watch Queue repeat-all loop mode and persists queue state.
    pub(crate) fn set_queue_loop(&self, enabled: bool) {
        self.queue_loop.set(enabled);
        self.persist_watch_queue();
    }

    /// Persists the current session Watch Queue to SQLite (`watch_queue_items` + `watch_queue_meta`).
    pub(crate) fn persist_watch_queue(&self) {
        let items = self.watch_queue.get_untracked();
        let shuffle = self.queue_shuffle.get_untracked();
        let looping = self.queue_loop.get_untracked();
        let now = unix_now();
        let mut model = WatchQueue::new();
        model.set_loop_mode(if looping {
            QueueLoopMode::RepeatAll
        } else {
            QueueLoopMode::Off
        });
        model.enqueue_batch(items, QueueInsertPosition::AppendLast, None, now);
        if shuffle {
            model.set_shuffle(QueueShuffleMode::Shuffled, 0xA5A5_5A5A);
        }
        self.watch_queue_model
            .with(|cell| *cell.borrow_mut() = model.clone());
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.save_watch_queue(&model, now);
            }
        });
    }

    /// Loads the persisted Watch Queue session snapshot from SQLite.
    pub(crate) fn load_persisted_watch_queue(&self) {
        let loaded = self.db.with(|db| {
            db.borrow()
                .as_ref()
                .and_then(|store| store.load_watch_queue().ok())
        });
        if let Some(model) = loaded {
            let videos: Vec<VideoSummary> = model.items().iter().map(|i| i.video.clone()).collect();
            self.queue_loop
                .set(!matches!(model.loop_mode(), QueueLoopMode::Off));
            self.queue_shuffle
                .set(matches!(model.shuffle_mode(), QueueShuffleMode::Shuffled));
            self.watch_queue.set(videos);
            self.watch_queue_model
                .with(|cell| *cell.borrow_mut() = model);
        }
    }

    // =========================================================================
    // 6. DISTRACTION-FREE CONTENT FILTER ENGINE & CHANNEL OVERRIDES
    // =========================================================================

    /// Evaluates a [`VideoSummary`] against [`ContentFilterEngine`] (keywords, regexes, duration
    /// bounds, hidden channels, dismissed videos, hide-watched, hide-shorts, hide-live, and
    /// per-channel overrides).
    #[must_use]
    pub(crate) fn should_show_video(&self, video: &VideoSummary, surface: FilterSurface) -> bool {
        let distraction = self.settings.with(|s| s.distraction.clone());
        let completion_pct = self.settings.with(|s| s.privacy.watched_completion_percent);
        let engine = match ContentFilterEngine::compile(&distraction) {
            Ok(e) => e,
            Err(_) => {
                let mut fallback = distraction;
                fallback.forbidden_title_regexes.clear();
                match ContentFilterEngine::compile(&fallback) {
                    Ok(e) => e,
                    Err(_) => return true,
                }
            }
        };
        let is_watched = self.history.with(|hist| {
            hist.iter().any(|h| {
                if h.video.id != video.id {
                    return false;
                }
                match h.video.duration_secs.or(video.duration_secs) {
                    Some(dur) if dur > 0 => {
                        h.progress_secs.saturating_mul(100)
                            >= dur.saturating_mul(u64::from(completion_pct))
                    }
                    _ => h.progress_secs > 0,
                }
            })
        });
        let is_subscribed = self
            .subscriptions
            .with(|subs| subs.iter().any(|s| s.channel_id == video.channel_id));
        let ov = self
            .channel_overrides
            .with(|map| map.get(video.channel_id.as_str()).cloned());
        let ctx = VideoFilterContext {
            surface,
            is_watched,
            is_subscribed,
            is_members_only: false,
            is_ai_generated: false,
            channel_override: ov.as_ref(),
        };
        engine.evaluate(video, &ctx).is_allowed()
    }

    /// Marks `video_id` as "Not Interested" (persisted in `distraction.dismissed_video_ids`).
    pub(crate) fn dismiss_video(&self, video_id: VideoId) {
        self.update_settings(|s| {
            if !s
                .distraction
                .dismissed_video_ids
                .iter()
                .any(|id| id == video_id.as_str())
            {
                s.distraction
                    .dismissed_video_ids
                    .push(video_id.as_str().to_owned());
            }
        });
        self.status_toast
            .set(Some("Video hidden (Not Interested)".to_owned()));
    }

    /// Hides an uploader channel globally (`distraction.hidden_channels`).
    pub(crate) fn hide_channel(&self, channel_id: ChannelId) {
        self.update_settings(|s| {
            if !s
                .distraction
                .hidden_channels
                .iter()
                .any(|id| id.eq_ignore_ascii_case(channel_id.as_str()))
            {
                s.distraction
                    .hidden_channels
                    .push(channel_id.as_str().to_owned());
            }
        });
        self.status_toast.set(Some(
            "Channel hidden from feeds & recommendations".to_owned(),
        ));
    }

    /// Clears all dismissed "Not Interested" video IDs.
    pub(crate) fn clear_dismissed_videos(&self) {
        self.update_settings(|s| s.distraction.dismissed_video_ids.clear());
        self.status_toast
            .set(Some("Cleared dismissed videos list".to_owned()));
    }

    /// Adds a case-insensitive forbidden title keyword filter.
    pub(crate) fn add_forbidden_keyword(&self, keyword: String) {
        let trimmed = keyword.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        self.update_settings(|s| {
            if !s
                .distraction
                .forbidden_title_terms
                .iter()
                .any(|k| k.eq_ignore_ascii_case(&trimmed))
            {
                s.distraction.forbidden_title_terms.push(trimmed);
            }
        });
    }

    /// Removes a forbidden title keyword filter.
    pub(crate) fn remove_forbidden_keyword(&self, keyword: &str) {
        self.update_settings(|s| {
            s.distraction
                .forbidden_title_terms
                .retain(|k| !k.eq_ignore_ascii_case(keyword));
        });
    }

    /// Validates and adds a regex title filter.
    pub(crate) fn add_forbidden_regex(&self, pattern: String) {
        let trimmed = pattern.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let mut test_cfg = self.settings.with_untracked(|s| s.distraction.clone());
        test_cfg.forbidden_title_regexes.push(trimmed.clone());
        if let Err(err) = ContentFilterEngine::compile(&test_cfg) {
            self.status_toast
                .set(Some(format!("Invalid regex filter: {err}")));
            return;
        }
        self.update_settings(|s| {
            if !s.distraction.forbidden_title_regexes.contains(&trimmed) {
                s.distraction.forbidden_title_regexes.push(trimmed);
            }
        });
    }

    /// Removes a regex title filter.
    pub(crate) fn remove_forbidden_regex(&self, pattern: &str) {
        self.update_settings(|s| {
            s.distraction
                .forbidden_title_regexes
                .retain(|p| p != pattern);
        });
    }

    /// Persists a per-channel playback speed, SponsorBlock exclusion, and filter override in SQLite.
    pub(crate) fn set_channel_override(&self, filter: ChannelFilterOverride) {
        let cid = filter.channel_id.clone();
        let now = unix_now();
        let stored_ov = StoredChannelOverride {
            filter: filter.clone(),
            rss_etag: None,
            rss_last_modified: None,
            updated_at_unix: now,
        };
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.set_channel_override(&stored_ov);
            }
        });
        self.channel_overrides.update(|map| {
            map.insert(cid.as_str().to_owned(), filter.clone());
        });
        // Sync SponsorBlock excluded_channels if toggled here.
        self.update_settings(|s| {
            let list = &mut s.enrichment.excluded_channels;
            if filter.exclude_sponsorblock {
                if !list.iter().any(|c| c == cid.as_str()) {
                    list.push(cid.as_str().to_owned());
                }
            } else {
                list.retain(|c| c != cid.as_str());
            }
        });
        if let Some(rate) = filter.playback_rate
            && self
                .watch_video
                .with_untracked(|v| v.as_ref().is_some_and(|d| d.summary.channel_id == cid))
        {
            self.set_playback_rate(rate);
        }
        self.status_toast
            .set(Some("Saved per-channel overrides".to_owned()));
    }

    /// Returns the configured [`ChannelFilterOverride`] for `channel_id` (or inherit-all default).
    #[must_use]
    pub(crate) fn get_channel_override(&self, channel_id: &ChannelId) -> ChannelFilterOverride {
        self.channel_overrides.with_untracked(|map| {
            map.get(channel_id.as_str())
                .cloned()
                .unwrap_or_else(|| ChannelFilterOverride::inherit_all(channel_id.clone()))
        })
    }

    // =========================================================================
    // 7. WATCHED PROGRESS MODE, BADGES & DEARROW CARD BATCHING
    // =========================================================================

    /// Explicitly persists the current Watch playback timestamp (used by `WatchedProgressMode::Manual`).
    pub(crate) fn save_current_watch_progress(&self) {
        let Some(video) = self.watch_video.get_untracked() else {
            return;
        };
        let pos = self.playback_pos_secs.get_untracked().max(0.0) as u64;
        self.last_history_saved_secs.set(pos);
        self.record_history_entry(HistoryEntry {
            video: video.summary,
            progress_secs: pos,
            watched_at_unix: unix_now(),
            last_playlist_id: None,
        });
        self.show_osd("Saved Watch Progress");
    }

    /// Returns watched progress ratio `0.0..=1.0` for `video_id` so cards can draw a bottom bar.
    #[must_use]
    pub(crate) fn video_watch_progress_ratio(&self, video_id: &VideoId) -> Option<f32> {
        self.history.with(|hist| {
            let entry = hist.iter().find(|h| &h.video.id == video_id)?;
            if entry.progress_secs == 0 {
                return None;
            }
            let dur = entry.video.duration_secs.filter(|&d| d > 0)?;
            Some((entry.progress_secs as f32 / dur as f32).clamp(0.0, 1.0))
        })
    }

    /// Returns `true` when `video_id` is saved in at least one local playlist.
    #[must_use]
    pub(crate) fn is_video_in_any_playlist(&self, video_id: &VideoId) -> bool {
        if !self
            .settings
            .with(|s| s.appearance.show_playlist_membership_badge)
        {
            return false;
        }
        self.playlist_entries.with(|map| {
            map.values()
                .any(|list| list.iter().any(|e| &e.video.id == video_id))
        })
    }

    /// Looks up cached DeArrow branding for `video_id` for Browse / Search / Channel cards.
    #[must_use]
    pub(crate) fn dearrow_for_video(&self, video_id: &VideoId) -> Option<DeArrowBranding> {
        let enabled = self.settings.with(|s| {
            s.enrichment.dearrow_titles_enabled || s.enrichment.dearrow_thumbnails_enabled
        });
        if !enabled {
            return None;
        }
        self.dearrow_card_cache
            .with(|map| map.get(video_id.as_str()).cloned())
    }

    /// Batch-fetches DeArrow branding for visible video cards off the UI thread when DeArrow is enabled.
    pub(crate) fn prefetch_dearrow_for_videos(&self, video_ids: &[VideoId]) {
        if self.is_in_memory || video_ids.is_empty() {
            return;
        }
        let enabled = self.settings.with_untracked(|s| {
            s.enrichment.dearrow_titles_enabled || s.enrichment.dearrow_thumbnails_enabled
        });
        if !enabled {
            return;
        }
        let missing: Vec<VideoId> = self.dearrow_card_cache.with_untracked(|cache| {
            video_ids
                .iter()
                .filter(|id| !cache.contains_key(id.as_str()))
                .cloned()
                .collect()
        });
        if missing.is_empty() {
            return;
        }
        let hub = self.enrichment_arc();
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || hub.fetch_dearrow_batch(&missing)).await;
            if let Ok(found) = res
                && !found.is_empty()
            {
                this.dearrow_card_cache.update(|cache| {
                    for (vid, branding) in found {
                        cache.insert(vid.as_str().to_owned(), branding);
                    }
                });
            }
        });
    }

    // =========================================================================
    // 8. TRACKS, CAPTIONS, AUDIO DEVICES, FRAME STEP, A-B LOOP, CHAPTERS, STORYBOARD
    // =========================================================================

    /// Selects a specific `libmpv` audio track ID (`"auto"`, numeric id, or `"no"`).
    pub(crate) fn select_audio_track(&self, track_id: String) {
        self.active_audio_track_id.set(track_id.clone());
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.select_audio_track(&track_id);
        }
        self.show_osd(format!("Audio track: {track_id}"));
    }

    /// Selects a subtitle language track (`None` hides subtitles) and loads its synced transcript.
    pub(crate) fn select_caption_track(&self, language_code: Option<String>) {
        self.active_caption_lang.set(language_code.clone());
        self.captions_enabled.set(language_code.is_some());
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.select_caption(language_code.as_deref());
            self.poll_native_telemetry_once();
        }
        if let Some(ref lang) = language_code
            && let Some(manifest) = self.watch_manifest.get_untracked()
            && let Some(track) = manifest
                .captions
                .iter()
                .find(|c| c.language_code.eq_ignore_ascii_case(lang))
        {
            let cap_url = track.url.clone();
            let hub = self.enrichment_arc();
            let proxy = self.settings.with_untracked(|s| s.proxy.clone());
            let proxy_opt = proxy.enabled.then_some(proxy);
            let this = *self;
            self.spawn_on_root(async move {
                if let Ok(Ok(cues)) =
                    blocking(move || hub.fetch_transcript_from_url(&cap_url, proxy_opt.as_ref()))
                        .await
                {
                    this.transcript_cues.set(cues);
                }
            });
        }
        self.show_osd(match language_code {
            Some(ref lang) => format!("Captions: {lang}"),
            None => "Captions: Off".to_owned(),
        });
    }

    /// Loads a typed local `.vtt`/`.srt`/`.ass` subtitle path or URL directly into `libmpv`.
    pub(crate) fn load_external_subtitle_path(&self, raw_path: String) {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return;
        }
        let label = std::path::Path::new(trimmed)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "External".to_owned());
        if let Some(engine) = self.mpv_engine_arc() {
            if let Err(err) = engine.load_subtitle_url(trimmed, Some(&label)) {
                self.status_toast
                    .set(Some(format!("Subtitle load failed: {err}")));
                return;
            }
            self.poll_native_telemetry_once();
        }
        self.captions_enabled.set(true);
        self.active_caption_lang.set(Some(label.clone()));
        self.show_osd(format!("Loaded subtitle: {label}"));
    }

    /// Prompts for a local `.vtt`/`.srt`/`.ass` file and loads it into `libmpv` immediately.
    pub(crate) fn load_external_subtitle_file(&self) {
        if self.is_in_memory {
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Load External Subtitle File")
                .filter(FileFilter::new("Subtitles", ["vtt", "srt", "ass", "ssa"]))
                .open_file()
                .await;
            if let Ok(Some(path)) = picked {
                let path_str = path.display().to_string();
                let label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "External".to_owned());
                if let Some(engine) = this.mpv_engine_arc() {
                    let _ = engine.load_subtitle_url(&path_str, Some(&label));
                    this.poll_native_telemetry_once();
                }
                this.captions_enabled.set(true);
                this.active_caption_lang.set(Some(label.clone()));
                this.show_osd(format!("Loaded subtitle: {label}"));
            }
        });
    }

    /// Re-enumerates OS audio output devices from `libmpv`.
    pub(crate) fn refresh_audio_output_devices(&self) {
        if let Some(engine) = self.mpv_engine_arc()
            && engine.is_available()
        {
            self.audio_output_devices
                .set(engine.list_audio_device_entries());
        }
    }

    /// Switches the active OS audio output device (`None` or `"auto"` = system default).
    pub(crate) fn set_audio_output_device(&self, device_id: Option<String>) {
        let normalized = device_id.filter(|d| !d.trim().is_empty() && d != "auto");
        self.update_settings(|s| s.player.audio_output_device = normalized.clone());
        self.show_osd(format!(
            "Audio Output: {}",
            normalized.as_deref().unwrap_or("System Default")
        ));
    }

    /// Steps forward (`+1`) or backward (`-1`) by one single video frame while paused using
    /// native `libmpv` `frame-step` / `frame-back-step`.
    pub(crate) fn step_frame(&self, delta: i8) {
        if !matches!(self.current_route_untracked(), AppRoute::Watch(_)) {
            return;
        }
        self.set_playing(false);
        let stepped = self.mpv_engine_arc().is_some_and(|engine| {
            if !engine.is_available() {
                return false;
            }
            if delta >= 0 {
                engine.frame_step().is_ok()
            } else {
                engine.frame_back_step().is_ok()
            }
        });
        if stepped {
            self.poll_native_telemetry_once();
        } else {
            let fps = self
                .native_telemetry
                .with_untracked(|t| t.fps)
                .filter(|f| f.is_finite() && *f > 1.0)
                .unwrap_or(30.0);
            let frame_secs = 1.0 / fps;
            let cur = self.playback_pos_secs.get_untracked();
            let next = (cur + f64::from(delta) * frame_secs).max(0.0);
            self.playback_pos_secs.set(next);
            if let Some(engine) = self.mpv_engine_arc() {
                let _ = engine.seek_exact(next);
            }
        }
        self.show_osd(if delta >= 0 { "Frame +1" } else { "Frame -1" });
    }

    /// Sets A-B loop start point `A` to the current playback timestamp.
    pub(crate) fn set_ab_loop_point_a(&self) {
        let cur = self.playback_pos_secs.get_untracked().max(0.0);
        let dur = self
            .playback_duration_secs
            .get_untracked()
            .unwrap_or(cur + 30.0);
        let mut next_range = None;
        self.playback.update(|snap| {
            let start = Duration::from_secs_f64(cur);
            let end = snap
                .ab_loop
                .map(|ab| ab.end)
                .filter(|e| *e > start)
                .unwrap_or_else(|| Duration::from_secs_f64((cur + 30.0).min(dur.max(cur + 1.0))));
            let range = AbLoopRange { start, end };
            snap.ab_loop = Some(range);
            next_range = Some(range);
        });
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_ab_loop(next_range, self.watch_ab_repeats.get_untracked());
        }
        self.show_osd(format!("A-B Loop Start: {cur:.1}s"));
    }

    /// Sets A-B loop end point `B` to the current playback timestamp.
    pub(crate) fn set_ab_loop_point_b(&self) {
        let cur = self.playback_pos_secs.get_untracked().max(1.0);
        let mut next_range = None;
        self.playback.update(|snap| {
            let end = Duration::from_secs_f64(cur);
            let start = snap
                .ab_loop
                .map(|ab| ab.start)
                .filter(|s| *s < end)
                .unwrap_or_else(|| Duration::from_secs_f64((cur - 15.0).max(0.0)));
            let range = AbLoopRange { start, end };
            snap.ab_loop = Some(range);
            next_range = Some(range);
        });
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_ab_loop(next_range, self.watch_ab_repeats.get_untracked());
        }
        self.show_osd(format!("A-B Loop End: {cur:.1}s"));
    }

    /// Clears the active A-B repeat range.
    pub(crate) fn clear_ab_loop(&self) {
        self.playback.update(|snap| snap.ab_loop = None);
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.set_ab_loop(None, None);
        }
        self.show_osd("A-B Loop Cleared");
    }

    /// Updates the finite repeat count for the active A-B loop (`None` = infinite).
    pub(crate) fn set_ab_loop_repeats(&self, repeats: Option<u32>) {
        self.watch_ab_repeats.set(repeats);
        let ab = self.playback.with_untracked(|p| p.ab_loop);
        if ab.is_some()
            && let Some(engine) = self.mpv_engine_arc()
        {
            let _ = engine.set_ab_loop(ab, repeats);
        }
    }

    /// Jumps to the previous chapter boundary.
    pub(crate) fn jump_to_prev_chapter(&self) {
        let cur = self.playback_pos_secs.get_untracked().max(0.0) as u64;
        let target = self.watch_video.with_untracked(|opt| {
            opt.as_ref()
                .and_then(|d| previous_chapter_start(&d.chapters, cur))
        });
        if let Some(secs) = target {
            self.seek_to(secs as f64);
            self.show_osd("Previous Chapter");
        }
    }

    /// Jumps to the next chapter boundary.
    pub(crate) fn jump_to_next_chapter(&self) {
        let cur = self.playback_pos_secs.get_untracked().max(0.0) as u64;
        let target = self.watch_video.with_untracked(|opt| {
            opt.as_ref()
                .and_then(|d| next_chapter_start(&d.chapters, cur))
        });
        if let Some(secs) = target {
            self.seek_to(secs as f64);
            self.show_osd("Next Chapter");
        }
    }

    /// Returns the index of the currently active chapter at the live playhead.
    #[must_use]
    pub(crate) fn active_chapter_index(&self) -> Option<usize> {
        let pos = self.playback_pos_secs.get().max(0.0) as u64;
        self.watch_video.with(|opt| {
            opt.as_ref()
                .and_then(|d| enrich_active_chapter_index(&d.chapters, pos))
        })
    }

    /// Returns the index of the currently spoken transcript cue at the live playhead.
    #[must_use]
    pub(crate) fn active_transcript_cue_index(&self) -> Option<usize> {
        let pos = self.playback_pos_secs.get();
        self.transcript_cues.with(|cues| {
            cues.iter().rposition(|cue| {
                pos >= cue.start_secs && pos <= cue.start_secs + cue.duration_secs + 0.5
            })
        })
    }

    /// Computes the storyboard sprite sheet URL and crop rect for seekbar hover preview at `secs`.
    #[must_use]
    pub(crate) fn storyboard_frame_at(&self, secs: f64) -> Option<StoryboardFrame> {
        if self.settings.with_untracked(|s| s.player.low_data_mode) {
            return None;
        }
        self.watch_storyboard
            .with(|opt| opt.as_ref().and_then(|calc| calc.frame_at(secs)))
    }

    // =========================================================================
    // 9. SPONSORBLOCK FULL TRACKER (PROMPT, MUTE, HIGHLIGHT, WHITELIST, SUBMIT, VOTE)
    // =========================================================================

    /// Evaluates [`SponsorPlaybackTracker`] live at `position_secs` handling `AutoSkip`,
    /// `PromptToSkip`, `MuteAudio`, and per-channel whitelisting.
    pub(crate) fn evaluate_sponsorblock_at(&self, position_secs: f64) {
        if !self
            .settings
            .with_untracked(|s| s.enrichment.sponsorblock_enabled)
        {
            return;
        }
        let channel_id = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.channel_id.clone()));
        if let Some(ref cid) = channel_id
            && self.get_channel_override(cid).exclude_sponsorblock
        {
            return;
        }
        let decision = self
            .sponsor_tracker
            .with(|t| t.borrow_mut().evaluate(position_secs, channel_id.as_ref()));
        match decision {
            SponsorDecision::AutoSkip {
                segment,
                target_secs,
            } => {
                self.sponsor_prompt.set(None);
                self.restore_sponsor_mute_if_needed();
                if self
                    .settings
                    .with_untracked(|s| s.enrichment.show_skip_toast)
                {
                    self.skipped_toast.set(Some(SkippedSegmentToast {
                        category: segment.category,
                        restore_secs: position_secs,
                        skipped_to_secs: target_secs,
                    }));
                }
                if let Some(engine) = self.mpv_engine_arc() {
                    let _ = engine.seek(target_secs);
                }
                self.playback_pos_secs.set(target_secs);
                self.playback
                    .update(|snap| snap.position_secs = target_secs);
            }
            SponsorDecision::PromptToSkip {
                segment,
                target_secs,
            } => {
                self.restore_sponsor_mute_if_needed();
                let same = self
                    .sponsor_prompt
                    .with_untracked(|p| p.as_ref().is_some_and(|s| s.uuid == segment.uuid));
                if !same {
                    self.sponsor_prompt.set(Some(SponsorPromptState {
                        uuid: segment.uuid,
                        category: segment.category,
                        target_secs,
                    }));
                }
            }
            SponsorDecision::MuteAudio { .. } => {
                self.sponsor_prompt.set(None);
                if !self.sponsor_muted_active.get_untracked() {
                    self.sponsor_muted_active.set(true);
                    if let Some(engine) = self.mpv_engine_arc() {
                        let _ = engine.set_muted(true);
                    }
                    self.show_osd("SponsorBlock: Muted Segment");
                }
            }
            SponsorDecision::OverlayOnly { .. } | SponsorDecision::None => {
                if self.sponsor_prompt.with_untracked(Option::is_some) {
                    self.sponsor_prompt.set(None);
                }
                self.restore_sponsor_mute_if_needed();
            }
        }
    }

    fn restore_sponsor_mute_if_needed(&self) {
        if self.sponsor_muted_active.get_untracked() {
            self.sponsor_muted_active.set(false);
            let user_muted = self
                .playback
                .with_untracked(|p| matches!(p.mute, MuteMode::Muted));
            if let Some(engine) = self.mpv_engine_arc() {
                let _ = engine.set_muted(user_muted);
            }
        }
    }

    /// Accepts an active SponsorBlock `PromptToSkip` banner and jumps to the segment end.
    pub(crate) fn accept_sponsor_prompt(&self) {
        let Some(prompt) = self.sponsor_prompt.get_untracked() else {
            return;
        };
        let pos = self.playback_pos_secs.get_untracked();
        let target = self
            .sponsor_tracker
            .with(|t| t.borrow_mut().accept_prompt(&prompt.uuid, pos))
            .unwrap_or(prompt.target_secs);
        self.sponsor_prompt.set(None);
        self.skipped_toast.set(Some(SkippedSegmentToast {
            category: prompt.category,
            restore_secs: pos,
            skipped_to_secs: target,
        }));
        if let Some(engine) = self.mpv_engine_arc() {
            let _ = engine.seek(target);
        }
        self.playback_pos_secs.set(target);
    }

    /// Dismisses an active SponsorBlock `PromptToSkip` banner without skipping.
    pub(crate) fn dismiss_sponsor_prompt(&self) {
        self.sponsor_prompt.set(None);
    }

    /// Jumps directly to the SponsorBlock Point-of-Interest Highlight timestamp when present.
    pub(crate) fn jump_to_sponsor_highlight(&self) {
        if let Some(ts) = self.sponsor_highlight_secs.get_untracked() {
            self.seek_to(ts);
            self.show_osd("Jumped to Highlight");
        } else {
            self.show_osd("No Highlight segment on this video");
        }
    }

    /// Toggles SponsorBlock exclusion (whitelist) for `channel_id`.
    pub(crate) fn toggle_channel_sponsorblock_whitelist(&self, channel_id: &ChannelId) {
        let mut ov = self.get_channel_override(channel_id);
        ov.exclude_sponsorblock = !ov.exclude_sponsorblock;
        self.set_channel_override(ov);
    }

    /// Submits a community SponsorBlock segment (strictly opt-in, requires SponsorBlock enabled).
    pub(crate) fn submit_sponsor_segment(&self, action_type: SponsorSubmissionAction) {
        let Some(video) = self.watch_video.get_untracked() else {
            return;
        };
        let start = self
            .sponsor_submit_start
            .get_untracked()
            .trim()
            .parse::<f64>()
            .unwrap_or_else(|_| self.playback_pos_secs.get_untracked().max(0.0));
        let end = self
            .sponsor_submit_end
            .get_untracked()
            .trim()
            .parse::<f64>()
            .unwrap_or(start + 10.0);
        let category = self.sponsor_submit_category.get_untracked();
        let submission = SponsorSegmentSubmission {
            video_id: video.summary.id,
            start_secs: start,
            end_secs: end.max(start),
            category,
            action_type,
            description: None,
            video_duration_secs: self.playback_duration_secs.get_untracked(),
        };
        // Deterministic local pseudonymous ID (>= 32 hex chars) derived from device name; never
        // contains PII and is only sent when the user explicitly clicks Submit.
        let user_id = format!(
            "ecclesiatube_local_contributor_{:016x}",
            unix_now() as u64 ^ 0x51A7_E931_C4D2_B805
        );
        let hub = self.enrichment_arc();
        let this = *self;
        self.sponsor_submit_status
            .set(Some("Submitting segment...".to_owned()));
        self.spawn_on_root(async move {
            let res = blocking(move || hub.submit_sponsor_segment(&user_id, &submission)).await;
            match res {
                Ok(Ok(uuid)) => {
                    this.sponsor_submit_status
                        .set(Some(format!("Submitted segment ({uuid})")));
                }
                Ok(Err(err)) => {
                    this.sponsor_submit_status
                        .set(Some(format!("Submission failed: {err}")));
                }
                Err(err) => {
                    this.sponsor_submit_status
                        .set(Some(format!("Submission worker error: {err}")));
                }
            }
        });
    }

    /// Casts a community vote (`Upvote`, `Downvote`, or `Undo`) on a SponsorBlock segment.
    pub(crate) fn vote_sponsor_segment(&self, segment_uuid: &str, vote: SponsorVoteKind) {
        let uuid = segment_uuid.to_owned();
        let user_id = format!(
            "ecclesiatube_local_contributor_{:016x}",
            unix_now() as u64 ^ 0x51A7_E931_C4D2_B805
        );
        let hub = self.enrichment_arc();
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || hub.vote_sponsor_segment(&user_id, &uuid, vote)).await;
            match res {
                Ok(Ok(())) => {
                    this.status_toast
                        .set(Some("SponsorBlock vote recorded.".to_owned()));
                }
                Ok(Err(err)) => {
                    this.status_toast
                        .set(Some(format!("SponsorBlock vote failed: {err}")));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("SponsorBlock vote error: {err}")));
                }
            }
        });
    }

    // =========================================================================
    // 10. SHARE, CLEAN URL, QR CODE, OPEN IN BROWSER, RELOAD WATCH
    // =========================================================================

    /// Builds a clean canonical watch URL (zero tracking parameters), optionally at `at_secs`.
    #[must_use]
    pub(crate) fn build_share_url(&self, video_id: &VideoId, at_secs: Option<u64>) -> String {
        match at_secs.filter(|&t| t > 0) {
            Some(t) => format!("https://youtu.be/{}?t={t}", video_id.as_str()),
            None => format!("https://youtu.be/{}", video_id.as_str()),
        }
    }

    /// Copies a clean share URL for `video_id` (optionally with timestamp) to the OS clipboard.
    pub(crate) fn copy_share_url(&self, video_id: &VideoId, at_secs: Option<u64>) {
        let url = self.build_share_url(video_id, at_secs);
        drop(set_clipboard_text(url.clone()));
        self.show_osd("Copied Clean URL");
        self.status_toast.set(Some(format!("Copied: {url}")));
    }

    /// Generates and caches a crisp pure-Rust SVG QR code data URI for the active Watch video.
    pub(crate) fn refresh_share_qr(&self) {
        let Some(video) = self.watch_video.get_untracked() else {
            self.share_qr_data_uri.set(None);
            return;
        };
        let ts = if self.share_include_timestamp.get_untracked() {
            Some(self.playback_pos_secs.get_untracked().max(0.0) as u64)
        } else {
            None
        };
        let url = self.build_share_url(&video.summary.id, ts);
        match encode_qr_svg_data_uri(&url) {
            Ok(uri) => self.share_qr_data_uri.set(Some(uri)),
            Err(err) => {
                self.share_qr_data_uri.set(None);
                self.status_toast
                    .set(Some(format!("QR code generation failed: {err}")));
            }
        }
    }

    /// Opens `video_id` in the OS default browser (honoring `external_link_handling`).
    pub(crate) fn open_video_in_browser(&self, video_id: &VideoId) {
        let ts = self.playback_pos_secs.get_untracked().max(0.0) as u64;
        let url = if ts > 0 {
            format!(
                "https://www.youtube.com/watch?v={}&t={ts}s",
                video_id.as_str()
            )
        } else {
            format!("https://www.youtube.com/watch?v={}", video_id.as_str())
        };
        self.open_external_url(&url);
    }

    /// Opens or copies an external URL honoring `strip_tracking_query_params` and
    /// `general.external_link_handling`.
    pub(crate) fn open_external_url(&self, raw_url: &str) {
        let cleaned = if self
            .settings
            .with_untracked(|s| s.privacy.strip_tracking_query_params)
        {
            strip_tracking_params_from_url(raw_url)
        } else {
            raw_url.to_owned()
        };
        let policy = self
            .settings
            .with_untracked(|s| s.general.external_link_handling);
        match policy {
            ExternalLinkHandling::CopyToClipboard => {
                drop(set_clipboard_text(cleaned.clone()));
                self.status_toast
                    .set(Some(format!("Copied link to clipboard: {cleaned}")));
            }
            ExternalLinkHandling::OpenInDefaultBrowser
            | ExternalLinkHandling::PromptBeforeOpening => {
                if let Err(err) = open_url_in_browser(&cleaned) {
                    self.status_toast
                        .set(Some(format!("Unable to open browser: {err}")));
                }
            }
        }
    }

    /// Reloads the active Watch stream manifest cleanly while preserving the current timestamp.
    pub(crate) fn reload_watch_preserving_time(&self) {
        if let Some(router) = self.router_arc() {
            router.clear_caches();
        }
        self.retry_active_watch();
        self.show_osd("Reloading Stream...");
    }

    // =========================================================================
    // 11. COMMENTS SORT/PAGINATION/REPLIES & LIVE CHAT / REPLAY
    // =========================================================================

    /// Toggles comments sort mode between `Top` and `Newest` and refreshes/re-orders comments.
    pub(crate) fn toggle_comments_sort(&self) {
        let next = match self.comments_sort.get_untracked() {
            CommentsSort::Top => CommentsSort::Newest,
            CommentsSort::Newest => CommentsSort::Top,
        };
        self.comments_sort.set(next);
        self.comments.update(|list| match next {
            CommentsSort::Top => list.sort_by(|a, b| {
                b.is_pinned
                    .cmp(&a.is_pinned)
                    .then_with(|| b.like_count.cmp(&a.like_count))
            }),
            CommentsSort::Newest => {
                list.sort_by(|a, b| a.published_label.cmp(&b.published_label));
            }
        });
    }

    /// Fetches the next page of comments using `comments_continuation`.
    pub(crate) fn load_more_comments(&self) {
        if self.is_in_memory || self.comments_loading_more.get_untracked() {
            return;
        }
        let Some(token) = self.comments_continuation.get_untracked() else {
            return;
        };
        let Some(vid) = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()))
        else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let generation = self.watch_gen.get_untracked();
        self.comments_loading_more.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.fetch_comments(&vid, Some(&token))).await;
            if this.watch_gen.get_untracked() != generation {
                return;
            }
            this.comments_loading_more.set(false);
            if let Ok(Ok((more, next_tok))) = res {
                this.comments_continuation.set(next_tok);
                this.comments.update(|existing| {
                    let seen: HashSet<String> = existing.iter().map(|c| c.id.clone()).collect();
                    for c in more {
                        if !seen.contains(&c.id) {
                            existing.push(c);
                        }
                    }
                });
            }
        });
    }

    /// Fetches nested replies for a comment thread using `reply_continuation`.
    pub(crate) fn load_comment_replies(&self, parent_comment_id: &str, reply_continuation: &str) {
        if self.is_in_memory {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let parent_id = parent_comment_id.to_owned();
        let token = reply_continuation.to_owned();
        let generation = self.watch_gen.get_untracked();
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.fetch_comment_replies(&token)).await;
            if this.watch_gen.get_untracked() != generation {
                return;
            }
            if let Ok(Ok((replies, _))) = res {
                this.comment_replies.update(|map| {
                    map.insert(parent_id, replies);
                });
            }
        });
    }

    /// Loads live chat or archived VOD live-chat replay messages for the active Watch video.
    pub(crate) fn refresh_live_chat(&self, mode: LiveChatMode) {
        self.live_chat_mode.set(mode);
        if self.is_in_memory {
            return;
        }
        let Some(vid) = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()))
        else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let generation = self.watch_gen.get_untracked();
        self.live_chat_loading.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.fetch_live_chat(&vid, None, mode)).await;
            if this.watch_gen.get_untracked() != generation {
                return;
            }
            this.live_chat_loading.set(false);
            if let Ok(Ok(page)) = res {
                this.live_chat_mode.set(page.mode);
                this.live_chat_continuation.set(page.continuation);
                this.live_chat.set(page.entries);
            }
        });
    }

    /// Appends the next batch of live chat / replay messages using `live_chat_continuation`.
    pub(crate) fn load_more_live_chat(&self) {
        if self.is_in_memory || self.live_chat_loading.get_untracked() {
            return;
        }
        let Some(tok) = self.live_chat_continuation.get_untracked() else {
            return;
        };
        let Some(vid) = self
            .watch_video
            .with_untracked(|v| v.as_ref().map(|d| d.summary.id.clone()))
        else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let mode = self.live_chat_mode.get_untracked();
        let generation = self.watch_gen.get_untracked();
        self.live_chat_loading.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.fetch_live_chat(&vid, Some(&tok), mode)).await;
            if this.watch_gen.get_untracked() != generation {
                return;
            }
            this.live_chat_loading.set(false);
            if let Ok(Ok(page)) = res {
                this.live_chat_continuation.set(page.continuation);
                this.live_chat.update(|existing| {
                    let seen: HashSet<String> = existing.iter().map(|m| m.id.clone()).collect();
                    for msg in page.entries {
                        if !seen.contains(&msg.id) {
                            existing.push(msg);
                        }
                    }
                    if existing.len() > 250 {
                        let drop_n = existing.len() - 250;
                        existing.drain(0..drop_n);
                    }
                });
            }
        });
    }

    // =========================================================================
    // 12. OMNIBAR AUTOCOMPLETE, SEARCH PAGINATION, EXPLORE TABS & HASHTAGS
    // =========================================================================

    /// Handles omnibar text edits and schedules a debounced (`180 ms`) autocomplete suggestion
    /// fetch when `general.enable_search_suggestions` is opted in.
    pub(crate) fn on_omnibar_input_change(&self, next: &str) {
        self.omnibar_text.set(next.to_owned());
        let trimmed = next.trim();
        if trimmed.len() < 2
            || trimmed.contains("://")
            || self.is_in_memory
            || !self
                .settings
                .with_untracked(|s| s.general.enable_search_suggestions)
        {
            self.search_suggestions_open.set(false);
            return;
        }
        let gen_id = self.suggestions_gen.get_untracked().wrapping_add(1);
        self.suggestions_gen.set(gen_id);
        let query = trimmed.to_owned();
        let this = *self;
        self.root_owner.run(move || {
            drop(set_timeout(Duration::from_millis(180), move || {
                if this.suggestions_gen.get_untracked() != gen_id {
                    return;
                }
                let Some(router) = this.router_arc() else {
                    return;
                };
                this.spawn_on_root(async move {
                    let q_bg = query.clone();
                    let res = blocking(move || router.search_suggestions(&q_bg)).await;
                    if this.suggestions_gen.get_untracked() != gen_id {
                        return;
                    }
                    if let Ok(Ok(items)) = res {
                        let open = !items.is_empty();
                        this.search_suggestions.set(items);
                        this.search_suggestions_open.set(open);
                    }
                });
            }));
        });
    }

    /// Loads the next page of search results using `search_results.continuation`.
    pub(crate) fn load_more_search_results(&self) {
        if self.is_in_memory || self.search_loading_more.get_untracked() {
            return;
        }
        let (query, continuation) = self
            .search_results
            .with_untracked(|r| (r.query.clone(), r.continuation.clone()));
        let Some(token) = continuation else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let filters = self.search_filters.get_untracked();
        let generation = self.search_gen.get_untracked();
        self.search_loading_more.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.search(&query, &filters, Some(&token))).await;
            if this.search_gen.get_untracked() != generation {
                return;
            }
            this.search_loading_more.set(false);
            if let Ok(Ok(next_page)) = res {
                let mut new_video_ids = Vec::new();
                this.search_results.update(|cur| {
                    cur.continuation = next_page.continuation;
                    for item in next_page.items {
                        if let SearchResultItem::Video(ref v) = item {
                            new_video_ids.push(v.id.clone());
                        }
                        if !cur.items.contains(&item) {
                            cur.items.push(item);
                        }
                    }
                });
                this.prefetch_dearrow_for_videos(&new_video_ids);
            }
        });
    }

    /// Switches Explore between [`ExploreTab::Trending`] and [`ExploreTab::Popular`] and reloads.
    pub(crate) fn set_explore_tab(&self, tab: ExploreTab) {
        self.explore_tab.set(tab);
        self.refresh_explore();
    }

    /// Switches the active Explore discovery category and reloads regional hub videos.
    pub(crate) fn set_explore_category(&self, category: ExploreCategory) {
        if self.explore_category.get_untracked() != category {
            self.explore_category.set(category);
            self.refresh_explore();
        }
    }

    /// Navigates to `AppRoute::Hashtag` and fetches live videos tagged with `#hashtag`.
    pub(crate) fn open_hashtag(&self, raw_tag: String) {
        let normalized = raw_tag.trim().trim_start_matches('#').to_owned();
        if normalized.is_empty() {
            return;
        }
        self.active_hashtag.set(normalized.clone());
        self.hashtag_videos.set(Vec::new());
        self.navigate(AppRoute::Hashtag(normalized.clone()));
        if self.is_in_memory {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        self.hashtag_loading.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let tag_bg = normalized.clone();
            let res = blocking(move || router.fetch_hashtag_videos(&tag_bg)).await;
            this.hashtag_loading.set(false);
            match res {
                Ok(Ok(videos)) => {
                    let ids: Vec<VideoId> = videos.iter().take(24).map(|v| v.id.clone()).collect();
                    this.hashtag_videos.set(videos);
                    this.prefetch_dearrow_for_videos(&ids);
                }
                Ok(Err(err)) => {
                    this.status_toast
                        .set(Some(format!("Hashtag #{normalized} load failed: {err}")));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Hashtag worker error: {err}")));
                }
            }
        });
    }

    // =========================================================================
    // 13. CHANNEL EXTENDED TABS (HOME/VIDEOS/SHORTS/LIVE/PLAYLISTS/POSTS/RELEASES/PODCASTS/ABOUT)
    // =========================================================================

    /// Switches the active Channel page tab and fetches live 2026 InnerTube data + pagination
    /// token for that tab on demand.
    pub(crate) fn select_channel_extra_tab(&self, tab: ChannelExtraTab) {
        self.channel_extra_tab.set(tab);
        self.channel_loading_all.set(false);
        self.channel_loading_more.set(false);
        match tab {
            ChannelExtraTab::Videos => self.channel_tab.set(FeedKind::Videos),
            ChannelExtraTab::Shorts => self.channel_tab.set(FeedKind::Shorts),
            ChannelExtraTab::Live => self.channel_tab.set(FeedKind::Live),
            ChannelExtraTab::Posts => self.channel_tab.set(FeedKind::Posts),
            _ => {}
        }
        if self.is_in_memory {
            return;
        }
        let Some((cid, cname)) = self.active_channel.with_untracked(|c| {
            c.as_ref()
                .map(|d| (d.summary.id.clone(), d.summary.name.clone()))
        }) else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let generation = self.channel_gen.get_untracked();
        let tab_gen = self.channel_tab_gen.get_untracked().wrapping_add(1);
        self.channel_tab_gen.set(tab_gen);
        self.channel_loading.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            match tab {
                ChannelExtraTab::Home => {
                    let res = blocking(move || router.fetch_channel_home(&cid, Some(&cname))).await;
                    if this.channel_gen.get_untracked() != generation
                        || this.channel_tab_gen.get_untracked() != tab_gen
                    {
                        return;
                    }
                    this.channel_loading.set(false);
                    if let Ok(Ok(home)) = res {
                        let ids: Vec<VideoId> =
                            home.videos.iter().take(24).map(|v| v.id.clone()).collect();
                        this.channel_home_videos.set(home.videos);
                        this.channel_home_playlists.set(home.playlists);
                        this.prefetch_dearrow_for_videos(&ids);
                    }
                }
                ChannelExtraTab::Videos | ChannelExtraTab::Shorts | ChannelExtraTab::Live => {
                    let kind = match tab {
                        ChannelExtraTab::Shorts => FeedKind::Shorts,
                        ChannelExtraTab::Live => FeedKind::Live,
                        _ => FeedKind::Videos,
                    };
                    let res = blocking(move || {
                        router.fetch_channel_tab_page(&cid, Some(&cname), kind, None)
                    })
                    .await;
                    if this.channel_gen.get_untracked() != generation
                        || this.channel_tab_gen.get_untracked() != tab_gen
                    {
                        return;
                    }
                    this.channel_loading.set(false);
                    if let Ok(Ok(page)) = res {
                        let ids: Vec<VideoId> = page
                            .items
                            .iter()
                            .take(24)
                            .map(|f| f.video.id.clone())
                            .collect();
                        this.channel_continuation.set(page.continuation);
                        this.channel_feed_items.set(page.items);
                        this.prefetch_dearrow_for_videos(&ids);
                    }
                }
                ChannelExtraTab::Playlists => {
                    let res =
                        blocking(move || router.fetch_channel_playlists_page(&cid, None)).await;
                    if this.channel_gen.get_untracked() != generation
                        || this.channel_tab_gen.get_untracked() != tab_gen
                    {
                        return;
                    }
                    this.channel_loading.set(false);
                    if let Ok(Ok(page)) = res {
                        this.channel_playlists_continuation.set(page.continuation);
                        this.channel_playlists.set(page.items);
                    }
                }
                ChannelExtraTab::Posts => {
                    let res = blocking(move || router.fetch_channel_posts_page(&cid, None)).await;
                    if this.channel_gen.get_untracked() != generation
                        || this.channel_tab_gen.get_untracked() != tab_gen
                    {
                        return;
                    }
                    this.channel_loading.set(false);
                    if let Ok(Ok(page)) = res {
                        this.channel_posts_continuation.set(page.continuation);
                        this.channel_posts.set(page.items);
                    }
                }
                ChannelExtraTab::Releases => {
                    let res = blocking(move || {
                        router.fetch_channel_extended_tab_page(
                            &cid,
                            ChannelExtendedTab::Releases,
                            None,
                        )
                    })
                    .await;
                    if this.channel_gen.get_untracked() != generation
                        || this.channel_tab_gen.get_untracked() != tab_gen
                    {
                        return;
                    }
                    this.channel_loading.set(false);
                    if let Ok(Ok(page)) = res {
                        this.channel_releases_continuation.set(page.continuation);
                        this.channel_releases.set(page.items);
                    }
                }
                ChannelExtraTab::Podcasts => {
                    let res = blocking(move || {
                        router.fetch_channel_extended_tab_page(
                            &cid,
                            ChannelExtendedTab::Podcasts,
                            None,
                        )
                    })
                    .await;
                    if this.channel_gen.get_untracked() != generation
                        || this.channel_tab_gen.get_untracked() != tab_gen
                    {
                        return;
                    }
                    this.channel_loading.set(false);
                    if let Ok(Ok(page)) = res {
                        this.channel_podcasts_continuation.set(page.continuation);
                        this.channel_podcasts.set(page.items);
                    }
                }
                ChannelExtraTab::About => {
                    let res = blocking(move || router.fetch_channel_about(&cid)).await;
                    if this.channel_gen.get_untracked() != generation
                        || this.channel_tab_gen.get_untracked() != tab_gen
                    {
                        return;
                    }
                    this.channel_loading.set(false);
                    if let Ok(Ok(about)) = res {
                        this.channel_about.set(Some(about));
                    }
                }
            }
        });
    }

    /// Returns whether the currently active Channel page tab has a continuation token to load more.
    #[must_use]
    pub(crate) fn active_channel_tab_has_more(&self) -> bool {
        match self.channel_extra_tab.get() {
            ChannelExtraTab::Videos | ChannelExtraTab::Shorts | ChannelExtraTab::Live => {
                self.channel_continuation.with(Option::is_some)
            }
            ChannelExtraTab::Playlists => self.channel_playlists_continuation.with(Option::is_some),
            ChannelExtraTab::Posts => self.channel_posts_continuation.with(Option::is_some),
            ChannelExtraTab::Releases => self.channel_releases_continuation.with(Option::is_some),
            ChannelExtraTab::Podcasts => self.channel_podcasts_continuation.with(Option::is_some),
            ChannelExtraTab::Home | ChannelExtraTab::About => false,
        }
    }

    fn active_channel_continuation_untracked(&self, tab: ChannelExtraTab) -> Option<String> {
        match tab {
            ChannelExtraTab::Videos | ChannelExtraTab::Shorts | ChannelExtraTab::Live => {
                self.channel_continuation.get_untracked()
            }
            ChannelExtraTab::Playlists => self.channel_playlists_continuation.get_untracked(),
            ChannelExtraTab::Posts => self.channel_posts_continuation.get_untracked(),
            ChannelExtraTab::Releases => self.channel_releases_continuation.get_untracked(),
            ChannelExtraTab::Podcasts => self.channel_podcasts_continuation.get_untracked(),
            ChannelExtraTab::Home | ChannelExtraTab::About => None,
        }
    }

    /// Loads the next continuation page for the active Channel tab (`Videos`, `Shorts`, `Live`,
    /// `Playlists`, `Posts`, `Releases`, or `Podcasts`).
    pub(crate) fn load_more_channel_items(&self) {
        if self.is_in_memory || self.channel_loading_more.get_untracked() {
            return;
        }
        let tab = self.channel_extra_tab.get_untracked();
        let Some(token) = self.active_channel_continuation_untracked(tab) else {
            return;
        };
        let Some((cid, cname)) = self.active_channel.with_untracked(|c| {
            c.as_ref()
                .map(|d| (d.summary.id.clone(), d.summary.name.clone()))
        }) else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let generation = self.channel_gen.get_untracked();
        let tab_gen = self.channel_tab_gen.get_untracked();
        self.channel_loading_more.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            this.fetch_and_append_channel_page(ChannelPageContinuation {
                router,
                cid,
                cname,
                tab,
                token,
                generation,
                tab_gen,
            })
            .await;
            if this.channel_gen.get_untracked() == generation
                && this.channel_tab_gen.get_untracked() == tab_gen
            {
                this.channel_loading_more.set(false);
            }
        });
    }

    /// Streams all remaining continuation pages for the active Channel tab so the user can view
    /// the creator's complete catalog without manual repeated clicks.
    pub(crate) fn load_all_channel_items(&self) {
        if self.is_in_memory || self.channel_loading_all.get_untracked() {
            return;
        }
        let tab = self.channel_extra_tab.get_untracked();
        if self.active_channel_continuation_untracked(tab).is_none() {
            return;
        }
        let Some((cid, cname)) = self.active_channel.with_untracked(|c| {
            c.as_ref()
                .map(|d| (d.summary.id.clone(), d.summary.name.clone()))
        }) else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let generation = self.channel_gen.get_untracked();
        let tab_gen = self.channel_tab_gen.get_untracked();
        self.channel_loading_all.set(true);
        self.channel_loading_more.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            const MAX_PAGES: usize = 50;
            for _ in 0..MAX_PAGES {
                if !this.channel_loading_all.get_untracked()
                    || this.channel_gen.get_untracked() != generation
                    || this.channel_tab_gen.get_untracked() != tab_gen
                {
                    break;
                }
                let Some(token) = this.active_channel_continuation_untracked(tab) else {
                    break;
                };
                let progressed = this
                    .fetch_and_append_channel_page(ChannelPageContinuation {
                        router: Arc::clone(&router),
                        cid: cid.clone(),
                        cname: cname.clone(),
                        tab,
                        token,
                        generation,
                        tab_gen,
                    })
                    .await;
                if !progressed {
                    break;
                }
            }
            if this.channel_gen.get_untracked() == generation
                && this.channel_tab_gen.get_untracked() == tab_gen
            {
                this.channel_loading_all.set(false);
                this.channel_loading_more.set(false);
            }
        });
    }

    /// Stops an in-progress `Load All` continuation sweep on the active channel tab.
    pub(crate) fn stop_loading_all_channel_items(&self) {
        self.channel_loading_all.set(false);
    }

    async fn fetch_and_append_channel_page(&self, req: ChannelPageContinuation) -> bool {
        let ChannelPageContinuation {
            router,
            cid,
            cname,
            tab,
            token,
            generation,
            tab_gen,
        } = req;
        match tab {
            ChannelExtraTab::Videos | ChannelExtraTab::Shorts | ChannelExtraTab::Live => {
                let kind = match tab {
                    ChannelExtraTab::Shorts => FeedKind::Shorts,
                    ChannelExtraTab::Live => FeedKind::Live,
                    _ => FeedKind::Videos,
                };
                let res = blocking(move || {
                    router.fetch_channel_tab_page(&cid, Some(&cname), kind, Some(&token))
                })
                .await;
                if self.channel_gen.get_untracked() != generation
                    || self.channel_tab_gen.get_untracked() != tab_gen
                {
                    return false;
                }
                if let Ok(Ok(page)) = res {
                    let mut added = 0usize;
                    let mut new_ids = Vec::new();
                    self.channel_feed_items.update(|existing| {
                        let seen: HashSet<String> = existing
                            .iter()
                            .filter(|i| i.feed_kind == kind)
                            .map(|i| i.video.id.as_str().to_owned())
                            .collect();
                        for item in page.items {
                            if !seen.contains(item.video.id.as_str()) {
                                new_ids.push(item.video.id.clone());
                                existing.push(item);
                                added += 1;
                            }
                        }
                    });
                    self.channel_continuation.set(page.continuation.clone());
                    if !new_ids.is_empty() {
                        self.prefetch_dearrow_for_videos(&new_ids);
                    }
                    return added > 0 && page.continuation.is_some();
                }
                self.channel_continuation.set(None);
                false
            }
            ChannelExtraTab::Playlists => {
                let res =
                    blocking(move || router.fetch_channel_playlists_page(&cid, Some(&token))).await;
                if self.channel_gen.get_untracked() != generation
                    || self.channel_tab_gen.get_untracked() != tab_gen
                {
                    return false;
                }
                if let Ok(Ok(page)) = res {
                    let mut added = 0usize;
                    self.channel_playlists.update(|existing| {
                        let seen: HashSet<String> =
                            existing.iter().map(|p| p.id.as_str().to_owned()).collect();
                        for pl in page.items {
                            if !seen.contains(pl.id.as_str()) {
                                existing.push(pl);
                                added += 1;
                            }
                        }
                    });
                    self.channel_playlists_continuation
                        .set(page.continuation.clone());
                    return added > 0 && page.continuation.is_some();
                }
                self.channel_playlists_continuation.set(None);
                false
            }
            ChannelExtraTab::Posts => {
                let res =
                    blocking(move || router.fetch_channel_posts_page(&cid, Some(&token))).await;
                if self.channel_gen.get_untracked() != generation
                    || self.channel_tab_gen.get_untracked() != tab_gen
                {
                    return false;
                }
                if let Ok(Ok(page)) = res {
                    let mut added = 0usize;
                    self.channel_posts.update(|existing| {
                        let seen: HashSet<String> =
                            existing.iter().map(|p| p.post_id.clone()).collect();
                        for post in page.items {
                            if !seen.contains(&post.post_id) {
                                existing.push(post);
                                added += 1;
                            }
                        }
                    });
                    self.channel_posts_continuation
                        .set(page.continuation.clone());
                    return added > 0 && page.continuation.is_some();
                }
                self.channel_posts_continuation.set(None);
                false
            }
            ChannelExtraTab::Releases | ChannelExtraTab::Podcasts => {
                let ext = if tab == ChannelExtraTab::Releases {
                    ChannelExtendedTab::Releases
                } else {
                    ChannelExtendedTab::Podcasts
                };
                let res = blocking(move || {
                    router.fetch_channel_extended_tab_page(&cid, ext, Some(&token))
                })
                .await;
                if self.channel_gen.get_untracked() != generation
                    || self.channel_tab_gen.get_untracked() != tab_gen
                {
                    return false;
                }
                let (items_sig, cont_sig) = if tab == ChannelExtraTab::Releases {
                    (self.channel_releases, self.channel_releases_continuation)
                } else {
                    (self.channel_podcasts, self.channel_podcasts_continuation)
                };
                if let Ok(Ok(page)) = res {
                    let mut added = 0usize;
                    items_sig.update(|existing| {
                        let seen: HashSet<String> =
                            existing.iter().map(|p| p.id.as_str().to_owned()).collect();
                        for pl in page.items {
                            if !seen.contains(pl.id.as_str()) {
                                existing.push(pl);
                                added += 1;
                            }
                        }
                    });
                    cont_sig.set(page.continuation.clone());
                    return added > 0 && page.continuation.is_some();
                }
                cont_sig.set(None);
                false
            }
            ChannelExtraTab::Home | ChannelExtraTab::About => false,
        }
    }

    /// Loads deeper full-page InnerTube uploads (beyond RSS's 15-item limit) for subscribed
    /// channels on the Subscriptions feed across the currently selected feed tab.
    pub(crate) fn load_deeper_subscription_uploads(&self) {
        if self.is_in_memory {
            return;
        }
        let kind = self.browse_feed_tab.get_untracked();
        if kind == FeedKind::Posts {
            return;
        }
        let subs: Vec<(ChannelId, String)> = self.subscriptions.with_untracked(|list| {
            list.iter()
                .filter(|s| {
                    s.channel_id.as_str().starts_with("UC") && s.channel_id.as_str().len() == 24
                })
                .take(12)
                .map(|s| (s.channel_id.clone(), s.channel_name.clone()))
                .collect()
        });
        if subs.is_empty() {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        self.feed_status_message.set(Some(format!(
            "Loading deeper {:?} uploads from {} channel(s)...",
            kind,
            subs.len()
        )));
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || {
                let mut all = Vec::new();
                for (cid, cname) in subs {
                    if let Ok(page1) = router.fetch_channel_tab_page(&cid, Some(&cname), kind, None)
                    {
                        all.extend(page1.items);
                        if let Some(tok) = page1.continuation
                            && let Ok(page2) =
                                router.fetch_channel_tab_page(&cid, Some(&cname), kind, Some(&tok))
                        {
                            all.extend(page2.items);
                        }
                    }
                }
                all
            })
            .await;
            if let Ok(items) = res {
                let count = items.len();
                this.merge_feed_items_live(items);
                this.feed_status_message.set(Some(format!(
                    "Loaded {count} full {:?} uploads across your subscribed channels.",
                    kind
                )));
            }
        });
    }

    /// Executes a remote in-channel search across the active channel's entire catalog via
    /// `ExtractionRouter::search_channel`.
    pub(crate) fn search_active_channel(&self, query: String) {
        let trimmed = query.trim().to_owned();
        self.channel_search.set(trimmed.clone());
        if trimmed.is_empty() {
            self.channel_search_results.set(Vec::new());
            return;
        }
        if self.is_in_memory {
            return;
        }
        let Some(cid) = self
            .active_channel
            .with_untracked(|c| c.as_ref().map(|d| d.summary.id.clone()))
        else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let generation = self.channel_gen.get_untracked();
        self.channel_search_loading.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.search_channel(&cid, &trimmed)).await;
            if this.channel_gen.get_untracked() != generation {
                return;
            }
            this.channel_search_loading.set(false);
            if let Ok(Ok(videos)) = res {
                this.channel_search_results.set(videos);
            }
        });
    }

    // =========================================================================
    // 14. REMOTE PLAYLIST VIEW & LOCAL PLAYLIST FULL CRUD + UNDO
    // =========================================================================

    /// Opens a remote public playlist (`AppRoute::RemotePlaylist`) and fetches all its videos.
    pub(crate) fn open_remote_playlist(&self, playlist_id: PlaylistId) {
        // If it already exists as a local playlist, open Playlists directly.
        if self
            .playlists
            .with_untracked(|pls| pls.iter().any(|p| p.id == playlist_id && p.is_local))
        {
            self.active_playlist_id.set(Some(playlist_id));
            self.navigate(AppRoute::Playlists);
            return;
        }
        self.remote_playlist_summary.set(None);
        self.remote_playlist_entries.set(Vec::new());
        self.remote_playlist_continuation.set(None);
        self.remote_playlist_loading_more.set(false);
        let route = AppRoute::RemotePlaylist(playlist_id.clone());
        self.navigate(route.clone());
        if self.is_in_memory {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        self.remote_playlist_loading.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let pid_bg = playlist_id.clone();
            let res = blocking(move || match router.fetch_playlist_page(&pid_bg, None, 0) {
                Ok(page) if !page.entries.is_empty() => Ok(page),
                _ => router.fetch_playlist(&pid_bg).map(|(summary, entries)| {
                    ecclesia_tube_extract::RemotePlaylistPage {
                        summary,
                        entries,
                        continuation: None,
                    }
                }),
            })
            .await;
            this.remote_playlist_loading.set(false);
            match res {
                Ok(Ok(page)) => {
                    let title = page.summary.title.clone();
                    this.remote_playlist_summary.set(Some(page.summary));
                    this.remote_playlist_entries.set(page.entries);
                    this.remote_playlist_continuation.set(page.continuation);
                    this.set_tab_title_for_route(&route, title);
                }
                Ok(Err(err)) => {
                    this.status_toast
                        .set(Some(format!("Playlist load failed: {err}")));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Playlist worker error: {err}")));
                }
            }
        });
    }

    /// Loads the next continuation page of entries for the open Remote Public Playlist.
    pub(crate) fn load_more_remote_playlist_items(&self) {
        if self.is_in_memory || self.remote_playlist_loading_more.get_untracked() {
            return;
        }
        let Some(token) = self.remote_playlist_continuation.get_untracked() else {
            return;
        };
        let Some(pid) = self
            .remote_playlist_summary
            .with_untracked(|s| s.as_ref().map(|pl| pl.id.clone()))
        else {
            return;
        };
        let Some(router) = self.router_arc() else {
            return;
        };
        let start_index = self.remote_playlist_entries.with_untracked(Vec::len);
        self.remote_playlist_loading_more.set(true);
        let this = *self;
        self.spawn_on_root(async move {
            let res =
                blocking(move || router.fetch_playlist_page(&pid, Some(&token), start_index)).await;
            this.remote_playlist_loading_more.set(false);
            if let Ok(Ok(page)) = res {
                this.remote_playlist_continuation.set(page.continuation);
                this.remote_playlist_entries.update(|existing| {
                    let seen: HashSet<String> = existing
                        .iter()
                        .map(|e| e.video.id.as_str().to_owned())
                        .collect();
                    for mut entry in page.entries {
                        if !seen.contains(entry.video.id.as_str()) {
                            entry.position = existing.len();
                            existing.push(entry);
                        }
                    }
                });
            }
        });
    }

    /// Saves the currently loaded remote playlist as a persistent local playlist in SQLite.
    /// When additional pagination pages exist beyond what is currently loaded, fetches the full
    /// playlist automatically before saving.
    pub(crate) fn save_remote_playlist_locally(&self) {
        let Some(summary) = self.remote_playlist_summary.get_untracked() else {
            return;
        };
        let has_more = self
            .remote_playlist_continuation
            .with_untracked(Option::is_some);
        let preloaded = (!has_more).then(|| self.remote_playlist_entries.get_untracked());
        self.save_youtube_playlist_as_local(summary, preloaded);
    }

    /// Saves any YouTube / remote playlist as a persistent local playlist in SQLite (fetching
    /// its full video list automatically when `preloaded_entries` is `None`).
    pub(crate) fn save_youtube_playlist_as_local(
        &self,
        summary: PlaylistSummary,
        preloaded_entries: Option<Vec<PlaylistEntry>>,
    ) {
        if let Some(entries) = preloaded_entries {
            self.persist_new_local_playlist(summary, entries);
            return;
        }
        if self.is_in_memory {
            self.persist_new_local_playlist(summary, Vec::new());
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let pid = summary.id.clone();
        let label = summary.title.clone();
        self.playlist_merge_busy.set(true);
        self.show_transient_toast(
            format!("Saving playlist \"{label}\"..."),
            Duration::from_secs(3),
        );
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.fetch_playlist(&pid)).await;
            this.playlist_merge_busy.set(false);
            match res {
                Ok(Ok((mut fetched_summary, entries))) => {
                    if fetched_summary.thumbnail_url.is_none() {
                        fetched_summary.thumbnail_url = summary.thumbnail_url;
                    }
                    if fetched_summary.title.trim().is_empty() {
                        fetched_summary.title = summary.title;
                    }
                    this.persist_new_local_playlist(fetched_summary, entries);
                }
                Ok(Err(err)) => {
                    this.status_toast
                        .set(Some(format!("Unable to save playlist \"{label}\": {err}")));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Playlist worker error: {err}")));
                }
            }
        });
    }

    fn persist_new_local_playlist(
        &self,
        mut summary: PlaylistSummary,
        entries: Vec<PlaylistEntry>,
    ) {
        let seq = self.alloc_seq();
        let Ok(local_id) = PlaylistId::try_new(format!("local-{}-{seq}", summary.id.as_str()))
        else {
            return;
        };
        let now = unix_now();
        summary.id = local_id.clone();
        summary.is_local = true;
        summary.is_protected = false;
        summary.item_count = entries.len();
        if summary.thumbnail_url.is_none() {
            summary.thumbnail_url = entries.first().and_then(|e| e.video.thumbnail_url.clone());
        }
        summary.updated_at_unix = now;
        let normalized_entries: Vec<PlaylistEntry> = entries
            .into_iter()
            .enumerate()
            .map(|(idx, mut e)| {
                e.position = idx;
                e.added_at_unix = now;
                if e.entry_id.trim().is_empty() {
                    e.entry_id = format!("{}:{idx}:{seq}", e.video.id.as_str());
                }
                e
            })
            .collect();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.create_playlist(&summary);
                for entry in &normalized_entries {
                    let _ =
                        store.add_playlist_item(&local_id, entry, DuplicatePolicy::AllowDuplicate);
                }
            }
        });
        let title = summary.title.clone();
        let count = normalized_entries.len();
        self.playlists.update(|pls| pls.push(summary));
        self.playlist_entries.update(|map| {
            map.insert(local_id.as_str().to_owned(), normalized_entries);
        });
        self.active_playlist_id.set(Some(local_id));
        self.show_transient_toast(
            format!("Saved local playlist \"{title}\" ({count} videos)"),
            Duration::from_secs(3),
        );
    }

    /// Opens the Combine / Merge Playlist modal to add a remote YouTube playlist into any saved
    /// local playlist (or save it as a new local playlist).
    pub(crate) fn open_merge_remote_playlist_modal(
        &self,
        summary: PlaylistSummary,
        preloaded_entries: Option<Vec<PlaylistEntry>>,
    ) {
        self.playlist_merge_url_draft.set(String::new());
        self.playlist_merge_source
            .set(Some(PlaylistMergeSource::Remote {
                summary,
                entries: preloaded_entries,
            }));
    }

    /// Opens the Combine / Merge Playlist modal to add another saved playlist or pasted YouTube
    /// playlist URL/ID into `target_id`.
    pub(crate) fn open_combine_into_playlist_modal(&self, target_id: PlaylistId) {
        let target_title = self
            .playlists
            .with_untracked(|pls| {
                pls.iter()
                    .find(|p| p.id == target_id)
                    .map(|p| p.title.clone())
            })
            .unwrap_or_else(|| target_id.as_str().to_owned());
        self.playlist_merge_url_draft.set(String::new());
        self.playlist_merge_source
            .set(Some(PlaylistMergeSource::IntoTarget {
                target_id,
                target_title,
            }));
    }

    /// Combines all non-duplicate entries from saved playlist `source_id` into `target_id`.
    pub(crate) fn merge_local_playlist_into(&self, source_id: &PlaylistId, target_id: &PlaylistId) {
        if source_id == target_id {
            return;
        }
        let source_entries = self
            .playlist_entries
            .with_untracked(|map| map.get(source_id.as_str()).cloned().unwrap_or_default());
        let source_title = self
            .playlists
            .with_untracked(|pls| {
                pls.iter()
                    .find(|p| &p.id == source_id)
                    .map(|p| p.title.clone())
            })
            .unwrap_or_else(|| source_id.as_str().to_owned());
        self.append_entries_into_local_playlist(target_id, &source_title, source_entries);
        self.playlist_merge_source.set(None);
    }

    /// Combines all non-duplicate entries from a remote YouTube playlist into `target_id`,
    /// fetching the playlist automatically if `preloaded_entries` is `None`.
    pub(crate) fn merge_remote_playlist_into(
        &self,
        summary: PlaylistSummary,
        preloaded_entries: Option<Vec<PlaylistEntry>>,
        target_id: PlaylistId,
    ) {
        if let Some(entries) = preloaded_entries {
            self.append_entries_into_local_playlist(&target_id, &summary.title, entries);
            self.playlist_merge_source.set(None);
            return;
        }
        if self.is_in_memory {
            self.append_entries_into_local_playlist(&target_id, &summary.title, Vec::new());
            self.playlist_merge_source.set(None);
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let pid = summary.id.clone();
        let src_title = summary.title.clone();
        self.playlist_merge_busy.set(true);
        self.show_transient_toast(
            format!("Fetching \"{src_title}\" to combine..."),
            Duration::from_secs(3),
        );
        let this = *self;
        self.spawn_on_root(async move {
            let res = blocking(move || router.fetch_playlist(&pid)).await;
            this.playlist_merge_busy.set(false);
            match res {
                Ok(Ok((fetched, entries))) => {
                    let label = if fetched.title.trim().is_empty() {
                        src_title
                    } else {
                        fetched.title
                    };
                    this.append_entries_into_local_playlist(&target_id, &label, entries);
                    this.playlist_merge_source.set(None);
                }
                Ok(Err(err)) => {
                    this.status_toast
                        .set(Some(format!("Unable to load playlist for merge: {err}")));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Playlist merge worker error: {err}")));
                }
            }
        });
    }

    /// Parses a pasted YouTube playlist URL or raw playlist ID, fetches all its videos, and
    /// combines them into saved playlist `target_id`.
    pub(crate) fn merge_youtube_playlist_url_into(&self, raw_input: String, target_id: PlaylistId) {
        let Some(playlist_id) = extract_playlist_id_from_input(&raw_input) else {
            self.status_toast.set(Some(
                "Enter a valid YouTube playlist URL (?list=...) or playlist ID (for example PL...)."
                    .to_owned(),
            ));
            return;
        };
        let placeholder = PlaylistSummary {
            id: playlist_id.clone(),
            title: format!("Playlist {}", playlist_id.as_str()),
            description: String::new(),
            item_count: 0,
            thumbnail_url: None,
            is_local: false,
            is_protected: false,
            updated_at_unix: 0,
        };
        self.merge_remote_playlist_into(placeholder, None, target_id);
    }

    fn append_entries_into_local_playlist(
        &self,
        target_id: &PlaylistId,
        source_label: &str,
        incoming: Vec<PlaylistEntry>,
    ) {
        let now = unix_now();
        let mut added_entries = Vec::new();
        let mut skipped = 0usize;
        let mut next_len = 0usize;
        let mut first_thumb: Option<String> = None;

        self.playlist_entries.update(|map| {
            let entries = map.entry(target_id.as_str().to_owned()).or_default();
            let mut existing_ids: HashSet<String> = entries
                .iter()
                .map(|e| e.video.id.as_str().to_owned())
                .collect();
            for item in incoming {
                if !existing_ids.insert(item.video.id.as_str().to_owned()) {
                    skipped += 1;
                    continue;
                }
                let seq = self.alloc_seq();
                let pos = entries.len();
                let new_entry = PlaylistEntry {
                    entry_id: format!("{}:{pos}:{seq}", item.video.id.as_str()),
                    video: item.video,
                    position: pos,
                    added_at_unix: now,
                };
                added_entries.push(new_entry.clone());
                entries.push(new_entry);
            }
            next_len = entries.len();
            first_thumb = entries.first().and_then(|e| e.video.thumbnail_url.clone());
        });

        let added_count = added_entries.len();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                for entry in &added_entries {
                    let _ =
                        store.add_playlist_item(target_id, entry, DuplicatePolicy::SkipIfPresent);
                }
            }
        });

        let mut target_title = target_id.as_str().to_owned();
        self.playlists.update(|pls| {
            if let Some(pl) = pls.iter_mut().find(|p| &p.id == target_id) {
                pl.item_count = next_len;
                pl.updated_at_unix = now;
                if pl.thumbnail_url.is_none() {
                    pl.thumbnail_url = first_thumb;
                }
                target_title = pl.title.clone();
            }
        });

        let msg = if skipped > 0 {
            format!(
                "Combined {added_count} videos from \"{source_label}\" into \"{target_title}\" ({skipped} duplicates skipped)"
            )
        } else {
            format!("Combined {added_count} videos from \"{source_label}\" into \"{target_title}\"")
        };
        self.show_transient_toast(msg, Duration::from_secs(4));
    }

    /// Copies a canonical YouTube playlist URL (`https://www.youtube.com/playlist?list=...`).
    pub(crate) fn copy_playlist_url(&self, playlist_id: &PlaylistId) {
        let url = format!(
            "https://www.youtube.com/playlist?list={}",
            playlist_id.as_str()
        );
        drop(set_clipboard_text(url.clone()));
        self.show_transient_toast(
            format!("Copied playlist URL: {url}"),
            Duration::from_secs(2),
        );
    }

    /// Calculates total duration, watched duration, and remaining time to finish across `entries`.
    #[must_use]
    pub(crate) fn compute_playlist_duration_stats(
        &self,
        entries: &[PlaylistEntry],
    ) -> PlaylistDurationStats {
        let mut stats = PlaylistDurationStats {
            total_count: entries.len(),
            ..PlaylistDurationStats::default()
        };
        for entry in entries {
            if let Some(dur) = entry.video.duration_secs {
                stats.known_count += 1;
                stats.total_secs = stats.total_secs.saturating_add(dur);
                let ratio = self
                    .video_watch_progress_ratio(&entry.video.id)
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                let watched = ((dur as f64) * f64::from(ratio)).round() as u64;
                let clamped_watched = watched.min(dur);
                stats.watched_secs = stats.watched_secs.saturating_add(clamped_watched);
                stats.remaining_secs = stats
                    .remaining_secs
                    .saturating_add(dur.saturating_sub(clamped_watched));
            }
        }
        stats
    }

    /// Calculates total duration and remaining time across a video slice (such as Watch Queue).
    #[must_use]
    pub(crate) fn compute_videos_duration_stats(
        &self,
        videos: &[VideoSummary],
    ) -> PlaylistDurationStats {
        let mut stats = PlaylistDurationStats {
            total_count: videos.len(),
            ..PlaylistDurationStats::default()
        };
        for video in videos {
            if let Some(dur) = video.duration_secs {
                stats.known_count += 1;
                stats.total_secs = stats.total_secs.saturating_add(dur);
                let ratio = self
                    .video_watch_progress_ratio(&video.id)
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                let watched = ((dur as f64) * f64::from(ratio)).round() as u64;
                let clamped_watched = watched.min(dur);
                stats.watched_secs = stats.watched_secs.saturating_add(clamped_watched);
                stats.remaining_secs = stats
                    .remaining_secs
                    .saturating_add(dur.saturating_sub(clamped_watched));
            }
        }
        stats
    }

    /// Opens the multi-playlist Add-to-Playlist modal for `video`.
    pub(crate) fn open_playlist_picker(&self, video: VideoSummary) {
        self.playlist_picker_video.set(Some(video));
    }

    /// Renames a local playlist and updates its description in SQLite.
    pub(crate) fn rename_playlist(
        &self,
        playlist_id: &PlaylistId,
        title: String,
        description: String,
    ) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return;
        }
        let now = unix_now();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.update_playlist_meta(playlist_id, trimmed, &description, now);
            }
        });
        self.playlists.update(|pls| {
            if let Some(pl) = pls.iter_mut().find(|p| &p.id == playlist_id) {
                pl.title = trimmed.to_owned();
                pl.description = description;
                pl.updated_at_unix = now;
            }
        });
    }

    /// Deletes a non-protected local playlist in SQLite.
    pub(crate) fn delete_playlist(&self, playlist_id: &PlaylistId) {
        let res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .delete_playlist(playlist_id)
                .map_err(|e| e.to_string()),
            None => Ok(()),
        });
        match res {
            Ok(()) => {
                self.playlists
                    .update(|pls| pls.retain(|p| &p.id != playlist_id));
                self.playlist_entries.update(|map| {
                    map.remove(playlist_id.as_str());
                });
                if self.active_playlist_id.get_untracked().as_ref() == Some(playlist_id) {
                    let next = self
                        .playlists
                        .with_untracked(|pls| pls.first().map(|p| p.id.clone()));
                    self.active_playlist_id.set(next);
                }
                self.status_toast.set(Some("Playlist deleted.".to_owned()));
            }
            Err(err) => {
                self.status_toast
                    .set(Some(format!("Unable to delete playlist: {err}")));
            }
        }
    }

    /// Reorders an item inside `playlist_id` up (`move_up = true`) or down (`move_up = false`).
    pub(crate) fn move_playlist_item(&self, playlist_id: &PlaylistId, index: usize, move_up: bool) {
        let key = playlist_id.as_str().to_owned();
        let target_opt = self.playlist_entries.with_untracked(|map| {
            let list = map.get(&key)?;
            if move_up && index > 0 && index < list.len() {
                Some(index - 1)
            } else if !move_up && index + 1 < list.len() {
                Some(index + 1)
            } else {
                None
            }
        });
        let Some(target) = target_opt else {
            return;
        };
        let now = unix_now();
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.reorder_playlist_item(playlist_id, index, target, now);
            }
        });
        self.playlist_entries.update(|map| {
            if let Some(list) = map.get_mut(&key)
                && index < list.len()
                && target < list.len()
            {
                let moved = list.remove(index);
                list.insert(target, moved);
                for (pos, entry) in list.iter_mut().enumerate() {
                    entry.position = pos;
                }
            }
        });
    }

    /// Removes an entry from `playlist_id` and stores an Undo record for one-click recovery.
    pub(crate) fn remove_playlist_item(&self, playlist_id: &PlaylistId, entry_id: &str) {
        let key = playlist_id.as_str().to_owned();
        let mut removed = None;
        let mut next_len = 0usize;
        self.playlist_entries.update(|map| {
            if let Some(list) = map.get_mut(&key)
                && let Some(pos) = list.iter().position(|e| e.entry_id == entry_id)
            {
                removed = Some(list.remove(pos));
                for (idx, e) in list.iter_mut().enumerate() {
                    e.position = idx;
                }
                next_len = list.len();
            }
        });
        if let Some(entry) = removed {
            self.db.with(|db| {
                if let Some(store) = db.borrow().as_ref() {
                    let _ = store.remove_playlist_item(playlist_id, entry_id);
                }
            });
            self.playlists.update(|pls| {
                if let Some(pl) = pls.iter_mut().find(|p| &p.id == playlist_id) {
                    pl.item_count = next_len;
                }
            });
            self.removed_playlist_undo
                .set(Some(RemovedPlaylistItemUndo {
                    playlist_id: playlist_id.clone(),
                    entry,
                }));
        }
    }

    /// Restores the most recently removed local playlist entry.
    pub(crate) fn undo_remove_playlist_item(&self) {
        let Some(undo) = self.removed_playlist_undo.get_untracked() else {
            return;
        };
        self.removed_playlist_undo.set(None);
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.add_playlist_item(
                    &undo.playlist_id,
                    &undo.entry,
                    DuplicatePolicy::AllowDuplicate,
                );
            }
        });
        let key = undo.playlist_id.as_str().to_owned();
        let mut next_len = 0usize;
        self.playlist_entries.update(|map| {
            let list = map.entry(key).or_default();
            let pos = undo.entry.position.min(list.len());
            list.insert(pos, undo.entry);
            next_len = list.len();
        });
        self.playlists.update(|pls| {
            if let Some(pl) = pls.iter_mut().find(|p| p.id == undo.playlist_id) {
                pl.item_count = next_len;
            }
        });
        self.status_toast
            .set(Some("Restored removed playlist item.".to_owned()));
    }

    /// Removes watched items from `playlist_id` honoring `library_ui.remove_only_fully_watched`.
    pub(crate) fn remove_watched_from_playlist(&self, playlist_id: &PlaylistId) {
        let policy = if self
            .settings
            .with_untracked(|s| s.library_ui.remove_only_fully_watched)
        {
            let pct = self
                .settings
                .with_untracked(|s| s.privacy.watched_completion_percent);
            WatchedRemovalPolicy::FullyWatchedOnly {
                completion_percent: pct,
            }
        } else {
            WatchedRemovalPolicy::AnyWatchProgress
        };
        let now = unix_now();
        let removed_count = self.db.with(|db| {
            db.borrow()
                .as_ref()
                .and_then(|store| {
                    store
                        .remove_watched_from_playlist(playlist_id, policy, now)
                        .ok()
                })
                .unwrap_or(0)
        });
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref()
                && let Ok(items) = store.list_playlist_items(playlist_id)
            {
                let count = items.len();
                self.playlist_entries.update(|map| {
                    map.insert(playlist_id.as_str().to_owned(), items);
                });
                self.playlists.update(|pls| {
                    if let Some(pl) = pls.iter_mut().find(|p| &p.id == playlist_id) {
                        pl.item_count = count;
                    }
                });
            }
        });
        self.status_toast.set(Some(format!(
            "Removed {removed_count} watched video(s) from playlist."
        )));
    }

    /// Exports a single playlist as a newline-separated `.txt` URL list via native Save dialog.
    pub(crate) fn export_playlist_txt(&self, playlist_id: &PlaylistId) {
        let content_res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .export_playlist_url_list(playlist_id)
                .map_err(|e| e.to_string()),
            None => Err("sqlite store unavailable".to_owned()),
        });
        let Ok(content) = content_res else {
            return;
        };
        self.save_text_with_dialog(
            format!("playlist-{}.txt", playlist_id.as_str()),
            "Plain Text URL List",
            "txt",
            content,
        );
    }

    /// Exports all local playlists as structured Portable JSON via native Save dialog.
    pub(crate) fn export_playlist_json(&self, playlist_id: &PlaylistId) {
        let content_res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .export_playlists(ExchangeFormat::PortableJson)
                .map_err(|e| e.to_string()),
            None => Err("sqlite store unavailable".to_owned()),
        });
        let Ok(content) = content_res else {
            return;
        };
        self.save_text_with_dialog(
            format!("playlist-{}.json", playlist_id.as_str()),
            "JSON Playlist",
            "json",
            content,
        );
    }

    /// Imports video URLs / bare video IDs from a `.txt` file into `playlist_id`.
    pub(crate) fn import_playlist_txt_from_file(&self, playlist_id: &PlaylistId) {
        if self.is_in_memory {
            return;
        }
        let pid = playlist_id.clone();
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Import Playlist URL List (.txt)")
                .filter(FileFilter::new("Text File", ["txt"]))
                .open_file()
                .await;
            let Ok(Some(path)) = picked else {
                return;
            };
            let Ok(Ok(payload)) = blocking(move || std::fs::read_to_string(&path)).await else {
                this.status_toast
                    .set(Some("Failed to read playlist text file.".to_owned()));
                return;
            };
            let now = unix_now();
            let res = this.db.with(|db| match db.borrow().as_ref() {
                Some(store) => store
                    .import_playlist_url_list(&pid, &payload, now)
                    .map_err(|e| e.to_string()),
                None => Err("sqlite store unavailable".to_owned()),
            });
            match res {
                Ok(report) => {
                    this.hydrate_from_sqlite();
                    this.status_toast.set(Some(format!(
                        "Imported {} video(s) into playlist.",
                        report.playlist_items_imported
                    )));
                }
                Err(err) => {
                    this.status_toast
                        .set(Some(format!("Playlist import failed: {err}")));
                }
            }
        });
    }

    // =========================================================================
    // 15. WATCH HISTORY CRUD & LOCAL ANALYTICS
    // =========================================================================

    /// Deletes a single video from Watch History in memory and SQLite.
    pub(crate) fn delete_history_entry(&self, video_id: &VideoId) {
        self.history
            .update(|hist| hist.retain(|h| &h.video.id != video_id));
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref() {
                let _ = store.delete_history_entry(video_id);
            }
        });
        self.refresh_history_stats();
    }

    /// Toggles a video between Watched (100% progress) and Unwatched (removed from history).
    pub(crate) fn toggle_video_watched(&self, video: &VideoSummary) {
        let already = self
            .history
            .with_untracked(|hist| hist.iter().any(|h| h.video.id == video.id));
        if already {
            self.delete_history_entry(&video.id);
            self.status_toast
                .set(Some(format!("Marked unwatched: {}", video.title)));
        } else {
            let full_secs = video.duration_secs.unwrap_or(1).max(1);
            self.record_history_entry(HistoryEntry {
                video: video.clone(),
                progress_secs: full_secs,
                watched_at_unix: unix_now(),
                last_playlist_id: None,
            });
            self.refresh_history_stats();
            self.status_toast
                .set(Some(format!("Marked watched: {}", video.title)));
        }
    }

    /// Prunes Watch History entries older than `days` days from SQLite.
    pub(crate) fn prune_history_older_than_days(&self, days: u32) {
        let cutoff = unix_now().saturating_sub(i64::from(days) * 86_400);
        let removed = self.db.with(|db| {
            db.borrow()
                .as_ref()
                .and_then(|store| store.prune_history_older_than(cutoff).ok())
                .unwrap_or(0)
        });
        self.hydrate_from_sqlite();
        self.status_toast.set(Some(format!(
            "Pruned {removed} Watch History entry(ies) older than {days} days."
        )));
    }

    /// Recomputes local-only Watch History statistics (`WatchHistoryStats`) from SQLite.
    pub(crate) fn refresh_history_stats(&self) {
        self.db.with(|db| {
            if let Some(store) = db.borrow().as_ref()
                && let Ok(stats) = store.watch_history_stats()
            {
                self.history_stats.set(stats);
            }
        });
    }

    // =========================================================================
    // 16. MULTI-FORMAT IMPORT / EXPORT & FULL ZIP ARCHIVE BACKUP
    // =========================================================================

    fn save_text_with_dialog(
        &self,
        suggested_name: String,
        filter_name: &'static str,
        ext: &'static str,
        payload: String,
    ) {
        let bytes_len = payload.len();
        if self.is_in_memory {
            self.export_status.set(Some(format!(
                "Exported {suggested_name} ({bytes_len} bytes)."
            )));
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let chosen = file_dialog()
                .title(format!("Export {filter_name}"))
                .file_name(suggested_name)
                .filter(FileFilter::new(filter_name, [ext]))
                .save_file()
                .await;
            if let Ok(Some(path)) = chosen {
                let res = blocking(move || std::fs::write(&path, payload).map(|_| path)).await;
                match res {
                    Ok(Ok(saved)) => {
                        this.export_status.set(Some(format!(
                            "Exported ({bytes_len} bytes) to {}",
                            saved.display()
                        )));
                    }
                    Ok(Err(err)) => {
                        this.export_status
                            .set(Some(format!("Export write failed: {err}")));
                    }
                    Err(err) => {
                        this.export_status
                            .set(Some(format!("Export worker error: {err}")));
                    }
                }
            }
        });
    }

    /// Exports local library data in `format` (`OPML`, `NDJSON`, `Takeout CSV/JSON`,
    /// `MobileSubscriptionsJson`, or `PortableJson`) to a user-selected file.
    pub(crate) fn export_data_to_file(&self, kind: DataExportKind, format: ExchangeFormat) {
        if matches!(format, ExchangeFormat::FullArchiveBackup) {
            self.export_full_zip_backup();
            return;
        }
        let profile_id = self.active_profile_id.get_untracked();
        let data_res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => match kind {
                DataExportKind::Subscriptions => store.export_subscriptions(&profile_id, format),
                DataExportKind::Playlists => store.export_playlists(format),
                DataExportKind::History => store.export_history(format),
                DataExportKind::SearchHistory => store.export_search_history_json(),
            }
            .map_err(|e| e.to_string()),
            None => Err("sqlite store unavailable".to_owned()),
        });
        let (ext, filter_name) = match format {
            ExchangeFormat::Opml => ("opml", "OPML 2.0 XML"),
            ExchangeFormat::NdjsonDb => ("db", "NDJSON Database"),
            ExchangeFormat::TakeoutCsv => ("csv", "CSV File"),
            _ => ("json", "JSON Document"),
        };
        let prefix = match kind {
            DataExportKind::Subscriptions => "ecclesiatube-subscriptions",
            DataExportKind::Playlists => "ecclesiatube-playlists",
            DataExportKind::History => "ecclesiatube-history",
            DataExportKind::SearchHistory => "ecclesiatube-search-history",
        };
        match data_res {
            Ok(payload) => {
                self.save_text_with_dialog(format!("{prefix}.{ext}"), filter_name, ext, payload);
            }
            Err(err) => {
                self.export_status
                    .set(Some(format!("Export failed: {err}")));
            }
        }
    }

    /// Imports library data from a user-selected file in `format` into SQLite and refreshes state.
    pub(crate) fn import_data_from_file(&self, kind: DataExportKind, format: ExchangeFormat) {
        if matches!(format, ExchangeFormat::FullArchiveBackup) {
            self.import_full_zip_backup();
            return;
        }
        if self.is_in_memory {
            return;
        }
        let profile_id = self.active_profile_id.get_untracked();
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Import Library Data")
                .filter(FileFilter::new(
                    "Supported Backups",
                    ["json", "opml", "xml", "csv", "db", "ndjson", "txt"],
                ))
                .open_file()
                .await;
            let Ok(Some(path)) = picked else {
                return;
            };
            let Ok(Ok(payload)) = blocking(move || std::fs::read_to_string(&path)).await else {
                this.export_status
                    .set(Some("Unable to read selected import file.".to_owned()));
                return;
            };
            let now = unix_now();
            let res = this.db.with(|db| match db.borrow().as_ref() {
                Some(store) => match kind {
                    DataExportKind::Subscriptions => {
                        store.import_subscriptions(&profile_id, format, &payload, now)
                    }
                    DataExportKind::Playlists => store.import_playlists(format, &payload, now),
                    DataExportKind::History => store.import_history(format, &payload, now),
                    DataExportKind::SearchHistory => {
                        store.import_search_history_json(&payload, now)
                    }
                }
                .map_err(|e| e.to_string()),
                None => Err("sqlite store unavailable".to_owned()),
            });
            match res {
                Ok(report) => {
                    this.hydrate_from_sqlite();
                    this.export_status.set(Some(format!(
                        "Imported {} subs, {} playlists ({} items), {} history, {} searches (skipped {}).",
                        report.subscriptions_imported,
                        report.playlists_imported,
                        report.playlist_items_imported,
                        report.history_imported,
                        report.search_history_imported,
                        report.skipped_records
                    )));
                }
                Err(err) => {
                    this.export_status
                        .set(Some(format!("Import failed: {err}")));
                }
            }
        });
    }

    /// Exports a single-file redacted ZIP full archive backup (`export_full_backup_bytes`).
    pub(crate) fn export_full_zip_backup(&self) {
        let now = unix_now();
        let bytes_res = self.db.with(|db| match db.borrow().as_ref() {
            Some(store) => store
                .export_full_backup_bytes(now)
                .map_err(|e| e.to_string()),
            None => Err("sqlite store unavailable".to_owned()),
        });
        let bytes = match bytes_res {
            Ok(b) => b,
            Err(err) => {
                self.export_status
                    .set(Some(format!("Full ZIP backup failed: {err}")));
                return;
            }
        };
        let len = bytes.len();
        if self.is_in_memory {
            self.export_status
                .set(Some(format!("Exported Full ZIP Backup ({len} bytes).")));
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let chosen = file_dialog()
                .title("Export Full ZIP Archive Backup")
                .file_name("ecclesiatube-full-backup.zip")
                .filter(FileFilter::new("ZIP Archive", ["zip"]))
                .save_file()
                .await;
            if let Ok(Some(path)) = chosen {
                let res = blocking(move || std::fs::write(&path, bytes).map(|_| path)).await;
                match res {
                    Ok(Ok(saved)) => {
                        this.export_status.set(Some(format!(
                            "Full ZIP Backup saved ({len} bytes, secrets redacted) to {}",
                            saved.display()
                        )));
                    }
                    Ok(Err(err)) => {
                        this.export_status
                            .set(Some(format!("ZIP write failed: {err}")));
                    }
                    Err(err) => {
                        this.export_status
                            .set(Some(format!("ZIP worker error: {err}")));
                    }
                }
            }
        });
    }

    /// Restores a single-file ZIP full archive backup via `Store::import_full_backup_bytes`.
    pub(crate) fn import_full_zip_backup(&self) {
        if self.is_in_memory {
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Restore Full ZIP Archive Backup")
                .filter(FileFilter::new("ZIP Archive", ["zip"]))
                .open_file()
                .await;
            let Ok(Some(path)) = picked else {
                return;
            };
            let Ok(Ok(bytes)) = blocking(move || std::fs::read(&path)).await else {
                this.export_status
                    .set(Some("Unable to read ZIP backup file.".to_owned()));
                return;
            };
            let res = this.db.with(|db| match db.borrow().as_ref() {
                Some(store) => store
                    .import_full_backup_bytes(&bytes)
                    .map_err(|e| e.to_string()),
                None => Err("sqlite store unavailable".to_owned()),
            });
            match res {
                Ok(report) => {
                    if report.settings_imported {
                        let reloaded = this.db.with(|db| {
                            db.borrow()
                                .as_ref()
                                .and_then(|s| s.load_settings().ok())
                        });
                        if let Some(s) = reloaded {
                            this.settings.set(s.clone());
                            this.apply_active_theme(&s);
                        }
                    }
                    this.hydrate_from_sqlite();
                    this.export_status.set(Some(format!(
                        "Restored backup: {} profiles, {} folders, {} subs, {} playlists, {} history, {} notes, {} saved searches.",
                        report.profiles_imported,
                        report.folders_imported,
                        report.subscriptions_imported,
                        report.playlists_imported,
                        report.history_imported,
                        report.study_notes_imported,
                        report.saved_searches_imported
                    )));
                }
                Err(err) => {
                    this.export_status
                        .set(Some(format!("Backup restore failed: {err}")));
                }
            }
        });
    }

    /// Imports a YouTube / Google Takeout export (`.zip` archive, `subscriptions.csv`, playlist
    /// `.csv`, `watch-history.json`, `watch-history.html`, `search-history.json`, or `.opml`).
    pub(crate) fn import_youtube_export_from_file(&self) {
        if self.is_in_memory {
            return;
        }
        let profile_id = self.active_profile_id.get_untracked();
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Import YouTube / Google Takeout Export")
                .filter(FileFilter::new(
                    "YouTube Exports",
                    ["zip", "csv", "json", "html", "htm", "opml", "xml", "db", "ndjson"],
                ))
                .open_file()
                .await;
            let Ok(Some(path)) = picked else {
                return;
            };
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("youtube-export")
                .to_owned();
            let Ok(Ok(bytes)) = blocking(move || std::fs::read(&path)).await else {
                this.export_status
                    .set(Some("Unable to read selected YouTube export file.".to_owned()));
                return;
            };
            let now = unix_now();
            let res = this.db.with(|db| match db.borrow().as_ref() {
                Some(store) => store
                    .import_youtube_export_bytes(&profile_id, &file_name, &bytes, now)
                    .map_err(|e| e.to_string()),
                None => Err("sqlite store unavailable".to_owned()),
            });
            match res {
                Ok(report) => {
                    this.hydrate_from_sqlite();
                    let summary = format!(
                        "YouTube import complete: {} subs, {} playlists ({} videos), {} history, {} searches (skipped {}).",
                        report.subscriptions_imported,
                        report.playlists_imported,
                        report.playlist_items_imported,
                        report.history_imported,
                        report.search_history_imported,
                        report.skipped_records
                    );
                    this.export_status.set(Some(summary.clone()));
                    this.show_transient_toast(summary, Duration::from_secs(5));
                }
                Err(err) => {
                    let msg = format!("YouTube import failed: {err}");
                    this.export_status.set(Some(msg.clone()));
                    this.status_toast.set(Some(msg));
                }
            }
        });
    }

    /// Imports a FreeShow export (`.project`, `.show`, `.shows`, `.zip`, or `.json`) by extracting
    /// all embedded YouTube video items into local playlists.
    pub(crate) fn import_freeshow_export_from_file(&self) {
        if self.is_in_memory {
            return;
        }
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Import FreeShow Export (.project / .show / .zip / .json)")
                .filter(FileFilter::new(
                    "FreeShow Exports",
                    ["project", "show", "shows", "zip", "json"],
                ))
                .open_file()
                .await;
            let Ok(Some(path)) = picked else {
                return;
            };
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("freeshow.project")
                .to_owned();
            let Ok(Ok(bytes)) = blocking(move || std::fs::read(&path)).await else {
                this.export_status.set(Some(
                    "Unable to read selected FreeShow export file.".to_owned(),
                ));
                return;
            };
            let now = unix_now();
            let res = this.db.with(|db| match db.borrow().as_ref() {
                Some(store) => store
                    .import_freeshow_export_bytes(&file_name, &bytes, now)
                    .map_err(|e| e.to_string()),
                None => Err("sqlite store unavailable".to_owned()),
            });
            match res {
                Ok(report) => {
                    this.hydrate_from_sqlite();
                    let summary = format!(
                        "FreeShow import complete: {} playlist(s), {} YouTube video(s) imported.",
                        report.playlists_imported, report.playlist_items_imported
                    );
                    this.export_status.set(Some(summary.clone()));
                    this.show_transient_toast(summary, Duration::from_secs(5));
                }
                Err(err) => {
                    let msg = format!("FreeShow import failed: {err}");
                    this.export_status.set(Some(msg.clone()));
                    this.status_toast.set(Some(msg));
                }
            }
        });
    }

    /// Auto-detects and imports an NDJSON database backup (`.db` / `.ndjson`) containing profiles,
    /// subscriptions, playlists, or watch history.
    pub(crate) fn import_ndjson_backup_from_file(&self) {
        if self.is_in_memory {
            return;
        }
        let profile_id = self.active_profile_id.get_untracked();
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Import NDJSON Database Backup (.db / .ndjson)")
                .filter(FileFilter::new("NDJSON Backup", ["db", "ndjson", "json"]))
                .open_file()
                .await;
            let Ok(Some(path)) = picked else {
                return;
            };
            let Ok(Ok(payload)) = blocking(move || std::fs::read_to_string(&path)).await else {
                this.export_status
                    .set(Some("Unable to read selected NDJSON backup file.".to_owned()));
                return;
            };
            let now = unix_now();
            let res = this.db.with(|db| match db.borrow().as_ref() {
                Some(store) => store
                    .import_auto_ndjson_db(&profile_id, &payload, now)
                    .map_err(|e| e.to_string()),
                None => Err("sqlite store unavailable".to_owned()),
            });
            match res {
                Ok(report) => {
                    this.hydrate_from_sqlite();
                    let summary = format!(
                        "NDJSON import complete: {} profiles, {} subs, {} playlists ({} items), {} history (skipped {}).",
                        report.profiles_imported,
                        report.subscriptions_imported,
                        report.playlists_imported,
                        report.playlist_items_imported,
                        report.history_imported,
                        report.skipped_records
                    );
                    this.export_status.set(Some(summary.clone()));
                    this.show_transient_toast(summary, Duration::from_secs(5));
                }
                Err(err) => {
                    let msg = format!("NDJSON import failed: {err}");
                    this.export_status.set(Some(msg.clone()));
                    this.status_toast.set(Some(msg));
                }
            }
        });
    }

    // =========================================================================
    // 17. ENCRYPTED ZERO-KNOWLEDGE CRDT MULTI-DEVICE SYNC
    // =========================================================================

    /// Updates persisted `settings.sync` and synchronizes the live [`SyncCoordinator`].
    pub(crate) fn update_sync_settings(&self, mutate: impl FnOnce(&mut SyncSettings)) {
        self.update_settings(|s| mutate(&mut s.sync));
        let sync = self.settings.with_untracked(|s| s.sync.clone());
        let cfg = SyncConfig {
            transport: sync.transport,
            folder_path: sync.folder_path.as_ref().map(PathBuf::from),
            webdav_url: sync.webdav_url.clone(),
            device_name: if sync.device_name.trim().is_empty() {
                "Desktop Workstation".to_owned()
            } else {
                sync.device_name
            },
        };
        let coord = SyncCoordinator::new(cfg.clone());
        let status = coord.status().clone();
        self.sync_coordinator
            .with(|cell| *cell.borrow_mut() = coord);
        self.sync_config.set(cfg);
        self.sync_status.set(status);
    }

    /// Executes an authenticated ECSP v1 encrypted CRDT push + pull/merge cycle over the
    /// configured transport (`LocalFolder`, `WebDav`, or `LanPeer`).
    pub(crate) fn sync_now(&self) {
        let sync_cfg = self.settings.with_untracked(|s| s.sync.clone());
        if matches!(sync_cfg.transport, SyncTransportKind::Disabled) {
            self.sync_message
                .set(Some("Select a sync transport before syncing.".to_owned()));
            return;
        }
        let passphrase = self.sync_passphrase_draft.get_untracked();
        if passphrase.trim().len() < 6 {
            self.sync_message.set(Some(
                "Enter an ECSP v1 sync passphrase (min 6 characters) to encrypt/decrypt envelopes."
                    .to_owned(),
            ));
            return;
        }
        let webdav_pass = self.sync_webdav_password_draft.get_untracked();
        let now = unix_now();
        let device_name = if sync_cfg.device_name.trim().is_empty() {
            "desktop".to_owned()
        } else {
            sync_cfg.device_name.trim().to_owned()
        };

        // Build local CRDT snapshot from SQLite (strictly omitting secrets).
        let mut clock = LogicalClock::new(device_name.clone());
        let mut local_state = SyncState::new();
        for prof in self.profiles.get_untracked() {
            local_state.put_profile(prof, &mut clock, now);
        }
        for folder in self.folders.get_untracked() {
            local_state.put_folder(folder, &mut clock, now);
        }
        let active_pid = self.active_profile_id.get_untracked();
        let memberships = self.channel_folder_memberships.get_untracked();
        let overrides = self.channel_overrides.get_untracked();
        for sub in self.subscriptions.get_untracked() {
            let fids = memberships
                .get(sub.channel_id.as_str())
                .cloned()
                .unwrap_or_default();
            let ov = overrides.get(sub.channel_id.as_str()).cloned();
            local_state.put_subscription(
                SyncedSubscription {
                    profile_id: active_pid.clone(),
                    subscription: sub,
                    folder_ids: fids,
                    channel_override: ov,
                },
                &mut clock,
                now,
            );
        }
        let entries_map = self.playlist_entries.get_untracked();
        for pl in self.playlists.get_untracked() {
            let pid = pl.id.clone();
            local_state.put_playlist_summary(pl, &mut clock, now);
            if let Some(items) = entries_map.get(pid.as_str()) {
                for item in items {
                    local_state.put_playlist_item(&pid, item.clone(), &mut clock, now);
                }
            }
        }
        for entry in self.history.get_untracked() {
            local_state.put_history_entry(entry, &mut clock, now);
        }

        let coord_cfg = SyncConfig {
            transport: sync_cfg.transport,
            folder_path: sync_cfg.folder_path.as_ref().map(PathBuf::from),
            webdav_url: sync_cfg.webdav_url.clone(),
            device_name,
        };
        let this = *self;
        self.sync_in_progress.set(true);
        self.sync_message
            .set(Some("Running encrypted ECSP v1 CRDT sync...".to_owned()));
        self.spawn_on_root(async move {
            let outcome = blocking(move || -> Result<(SyncState, ecclesia_tube_sync::MergeSummary, String, ecclesia_tube_sync::SyncStatus), String> {
                let transport: Box<dyn SyncTransport> = match sync_cfg.transport {
                    SyncTransportKind::LocalFolder => {
                        let dir = sync_cfg
                            .folder_path
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(PathBuf::from)
                            .ok_or_else(|| "Sync folder path is required".to_owned())?;
                        Box::new(LocalFolderTransport::new(dir))
                    }
                    SyncTransportKind::WebDav => {
                        let url = sync_cfg
                            .webdav_url
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| "WebDAV URL is required".to_owned())?;
                        let creds = sync_cfg
                            .webdav_username
                            .as_deref()
                            .map(str::trim)
                            .filter(|u| !u.is_empty())
                            .map(|u| WebDavCredentials {
                                username: u.to_owned(),
                                password: webdav_pass,
                            });
                        let webdav =
                            WebDavTransport::try_new(url, creds).map_err(|e| e.to_string())?;
                        Box::new(webdav)
                    }
                    SyncTransportKind::LanPeer => {
                        let peer_raw = sync_cfg
                            .lan_peer
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| "LAN peer host:port is required".to_owned())?;
                        let addr: SocketAddr = peer_raw
                            .parse()
                            .map_err(|e| format!("Invalid LAN peer address `{peer_raw}`: {e}"))?;
                        Box::new(LanPeerTransport::new(addr))
                    }
                    SyncTransportKind::Disabled => {
                        return Err("Sync is disabled".to_owned());
                    }
                };
                let mut coord = SyncCoordinator::new(coord_cfg);
                let merge = coord
                    .pull_and_merge(transport.as_ref(), &mut local_state, &mut clock, &passphrase, now)
                    .map_err(|e| e.to_string())?;
                let pushed_id = coord
                    .push_state(transport.as_ref(), &local_state, &passphrase, now)
                    .map_err(|e| e.to_string())?;
                Ok((local_state, merge, pushed_id, coord.status().clone()))
            })
            .await;

            this.sync_in_progress.set(false);
            match outcome {
                Ok(Ok((merged_state, summary, pushed_id, status))) => {
                    // Apply merged CRDT entities into local SQLite.
                    this.db.with(|db| {
                        if let Some(store) = db.borrow().as_ref() {
                            for rec in merged_state.profiles.values() {
                                if let Some(ref p) = rec.value
                                    && store.get_profile(&p.id).ok().flatten().is_none()
                                {
                                    let _ = store.create_profile(p);
                                }
                            }
                            for rec in merged_state.folders.values() {
                                if let Some(ref f) = rec.value {
                                    let _ = store.create_folder(f);
                                }
                            }
                            for rec in merged_state.subscriptions.values() {
                                if let Some(ref s) = rec.value {
                                    let _ = store.upsert_subscription(&s.profile_id, &s.subscription);
                                    for fid in &s.folder_ids {
                                        let _ = store.assign_channel_to_folder(
                                            &s.profile_id,
                                            &s.subscription.channel_id,
                                            fid,
                                        );
                                    }
                                    if let Some(ref ov) = s.channel_override {
                                        let _ = store.set_channel_override(&StoredChannelOverride {
                                            filter: ov.clone(),
                                            rss_etag: None,
                                            rss_last_modified: None,
                                            updated_at_unix: now,
                                        });
                                    }
                                }
                            }
                            for (pid, pl) in &merged_state.playlists {
                                if let Some(ref sum) = pl.summary.value
                                    && store.get_playlist(pid).ok().flatten().is_none()
                                {
                                    let _ = store.create_playlist(sum);
                                }
                                for item_rec in pl.items.values() {
                                    if let Some(ref entry) = item_rec.value {
                                        let _ = store.add_playlist_item(
                                            pid,
                                            entry,
                                            DuplicatePolicy::SkipIfPresent,
                                        );
                                    }
                                }
                            }
                            for rec in merged_state.history.values() {
                                if let Some(ref h) = rec.value {
                                    let _ = store.record_watch_history(h);
                                }
                            }
                        }
                    });
                    this.sync_status.set(status);
                    this.hydrate_from_sqlite();
                    this.sync_message.set(Some(format!(
                        "Encrypted sync complete (pushed {pushed_id}; merged {} record(s)).",
                        summary.total_changes()
                    )));
                }
                Ok(Err(err)) => {
                    this.sync_message
                        .set(Some(format!("Sync failed: {err}")));
                }
                Err(err) => {
                    this.sync_message
                        .set(Some(format!("Sync worker error: {err}")));
                }
            }
        });
    }

    // =========================================================================
    // 18. PROXY / TOR CONNECTIVITY TEST & SELF-HOSTED INSTANCE HEALTH PROBE
    // =========================================================================

    /// Probes real outbound connectivity through the configured SOCKS5h/Tor or HTTP(S) proxy.
    pub(crate) fn test_proxy_connection(&self) {
        if self.is_in_memory {
            self.proxy_test_status
                .set(Some("Proxy test skipped in offline test mode.".to_owned()));
            return;
        }
        let proxy = self.settings.with_untracked(|s| s.proxy.clone());
        self.proxy_testing.set(true);
        self.proxy_test_status
            .set(Some("Probing outbound connection...".to_owned()));
        let this = *self;
        self.spawn_on_root(async move {
            let outcome = blocking(move || -> Result<String, String> {
                let agent = build_ureq_agent(
                    proxy.enabled.then_some(&proxy),
                    None,
                    Duration::from_secs(10),
                )
                .map_err(|e| e.to_string())?;
                let probe = probe_agent_connectivity(&agent, "https://www.youtube.com/robots.txt")
                    .map_err(|e| e.to_string())?;
                Ok(format!(
                    "Connected cleanly (HTTP {}, {} ms){}",
                    probe.status_code,
                    probe.latency_ms,
                    if proxy.enabled {
                        " via proxy"
                    } else {
                        " (direct)"
                    }
                ))
            })
            .await;
            this.proxy_testing.set(false);
            match outcome {
                Ok(Ok(msg)) => this.proxy_test_status.set(Some(msg)),
                Ok(Err(err)) => this
                    .proxy_test_status
                    .set(Some(format!("Connectivity error: {err}"))),
                Err(err) => this
                    .proxy_test_status
                    .set(Some(format!("Probe worker error: {err}"))),
            }
        });
    }

    /// Probes all configured self-hosted Invidious or Piped instances and ranks them by latency.
    pub(crate) fn probe_proxy_instances(&self) {
        if self.is_in_memory {
            return;
        }
        let Some(router) = self.router_arc() else {
            return;
        };
        let this = *self;
        self.status_toast.set(Some(
            "Probing configured privacy proxy instances...".to_owned(),
        ));
        self.spawn_on_root(async move {
            let res = blocking(move || router.probe_proxy_instances()).await;
            if let Ok(health) = res {
                let healthy_cnt = health.iter().filter(|h| h.healthy).count();
                let total = health.len();
                this.proxy_instance_health.set(health);
                this.status_toast.set(Some(format!(
                    "Instance probe complete: {healthy_cnt}/{total} healthy"
                )));
            }
        });
    }

    // =========================================================================
    // 19. SIGNED PACKS INSTALL / UNINSTALL & OPT-IN GITHUB RELEASE UPDATER
    // =========================================================================

    /// Installs an Ed25519-signed runtime pack from a local manifest JSON + ZIP archive pair.
    pub(crate) fn install_pack_from_file(&self) {
        if self.is_in_memory {
            return;
        }
        let packs_root = self.packs_dir.with(|d| d.clone());
        let this = *self;
        self.spawn_on_root(async move {
            let picked = file_dialog()
                .title("Select Signed Runtime Pack Manifest (.json)")
                .filter(FileFilter::new("Pack Manifest JSON", ["json"]))
                .open_file()
                .await;
            let Ok(Some(manifest_path)) = picked else {
                return;
            };
            let archive_path = manifest_path.with_extension("zip");
            let proxy = this.settings.with_untracked(|s| s.proxy.clone());
            this.pack_install_status.set(Some(
                "Verifying Ed25519 signature & installing pack...".to_owned(),
            ));
            let res = blocking(move || -> Result<String, String> {
                let raw = std::fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?;
                let manifest = parse_manifest_json(&raw).map_err(|e| e.to_string())?;
                let mgr = PackManager::new(packs_root);
                let receipt = if archive_path.is_file() {
                    mgr.install_from_archive_file(&manifest, &archive_path)
                        .map_err(|e| e.to_string())?
                } else {
                    let agent = build_streaming_ureq_agent(proxy.enabled.then_some(&proxy), None)
                        .map_err(|e| e.to_string())?;
                    mgr.download_and_install(&manifest, &agent, None)
                        .map_err(|e| e.to_string())?
                };
                Ok(format!("Installed {} v{}", receipt.id, receipt.version))
            })
            .await;
            match res {
                Ok(Ok(msg)) => {
                    this.pack_install_status.set(Some(msg));
                    this.refresh_packs();
                }
                Ok(Err(err)) => {
                    this.pack_install_status
                        .set(Some(format!("Pack install rejected: {err}")));
                }
                Err(err) => {
                    this.pack_install_status
                        .set(Some(format!("Pack worker error: {err}")));
                }
            }
        });
    }

    /// Uninstalls a managed runtime pack by [`PackId`] and refreshes the pack cards.
    pub(crate) fn uninstall_pack(&self, pack_id: &PackId) {
        let res = self
            .pack_manager
            .with(|mgr| mgr.uninstall(pack_id).map_err(|e| e.to_string()));
        match res {
            Ok(()) => {
                let cards = self.pack_manager.with(|mgr| make_pack_cards(mgr));
                self.packs.set(cards);
                self.pack_install_status
                    .set(Some(format!("Uninstalled pack {}", pack_id.as_str())));
            }
            Err(err) => {
                self.pack_install_status
                    .set(Some(format!("Uninstall failed: {err}")));
            }
        }
    }

    /// Runs the opt-in GitHub Releases SemVer update checker respecting configured proxy/Tor.
    pub(crate) fn check_for_updates(&self) {
        if self.is_in_memory {
            self.update_status.set(Some(
                "Update checker disabled in offline test mode.".to_owned(),
            ));
            return;
        }
        let proxy = self.settings.with_untracked(|s| s.proxy.clone());
        let current_ver = env!("CARGO_PKG_VERSION").to_owned();
        self.update_checking.set(true);
        self.update_status
            .set(Some("Checking GitHub Releases...".to_owned()));
        let this = *self;
        self.spawn_on_root(async move {
            let outcome = blocking(move || -> Result<UpdateCheckResult, String> {
                let checker =
                    UpdateChecker::new(UpdateCheckPolicy::Enabled, proxy.enabled.then_some(&proxy))
                        .map_err(|e| e.to_string())?;
                checker
                    .check_for_update(&current_ver)
                    .map_err(|e| e.to_string())
            })
            .await;
            this.update_checking.set(false);
            match outcome {
                Ok(Ok(UpdateCheckResult::UpdateAvailable { current, release })) => {
                    this.latest_release_url.set(Some(release.html_url));
                    this.update_status.set(Some(format!(
                        "Update available: v{} (installed v{})",
                        release.version, current
                    )));
                }
                Ok(Ok(UpdateCheckResult::UpToDate { current, .. })) => {
                    this.latest_release_url.set(None);
                    this.update_status
                        .set(Some(format!("Up to date (v{current})")));
                }
                Ok(Ok(UpdateCheckResult::Disabled)) => {
                    this.update_status
                        .set(Some("Update checks are disabled.".to_owned()));
                }
                Ok(Err(err)) => {
                    this.update_status
                        .set(Some(format!("Update check failed: {err}")));
                }
                Err(err) => {
                    this.update_status
                        .set(Some(format!("Update worker error: {err}")));
                }
            }
        });
    }

    // =========================================================================
    // 20. APPEARANCE CUSTOM ACCENTS, UI SCALE, TAB GROUPS, DEEP LINKS, MULTI-WINDOW
    // =========================================================================

    /// Sets or clears a custom `#RRGGBB` primary accent color override live.
    pub(crate) fn set_custom_accent(&self, hex: Option<String>) {
        self.update_settings(|s| s.appearance.accent_color_hex = hex);
    }

    /// Sets or clears a custom `#RRGGBB` secondary accent color override live.
    pub(crate) fn set_custom_secondary(&self, hex: Option<String>) {
        self.update_settings(|s| s.appearance.secondary_accent_hex = hex);
    }

    /// Adjusts global UI scale percentage (`50..=300%`) by `delta_pct` (`Ctrl+=` / `Ctrl+-`).
    pub(crate) fn adjust_ui_scale(&self, delta_pct: i16) {
        let next = self.settings.with_untracked(|s| {
            let cur = i16::try_from(s.appearance.ui_scale_percent).unwrap_or(100);
            u16::try_from((cur + delta_pct).clamp(50, 300)).unwrap_or(100)
        });
        self.update_settings(|s| s.appearance.ui_scale_percent = next);
        self.show_osd(format!("UI Zoom {next}%"));
    }

    /// Resets global UI scale percentage back to `100%` (`Ctrl+0`).
    pub(crate) fn reset_ui_scale(&self) {
        self.update_settings(|s| s.appearance.ui_scale_percent = 100);
        self.show_osd("UI Zoom 100%");
    }

    /// Returns `true` when the active tab is showing a multi-video collection, feed, channel, or
    /// library grid where `Ctrl+=`/`Ctrl+-`/`Ctrl+Wheel` zooms video card sizes.
    #[must_use]
    pub(crate) fn is_grid_zoom_route(&self) -> bool {
        !matches!(
            self.current_route_untracked(),
            AppRoute::Watch(_) | AppRoute::Recap
        )
    }

    /// Returns the reactive multi-video grid zoom percentage (`50..=200`, default `100`).
    #[must_use]
    pub(crate) fn grid_zoom_percent(&self) -> u16 {
        self.settings
            .with(|s| s.appearance.thumbnail_scale_percent.clamp(50, 200))
    }

    /// Returns the reactive scale multiplier (`0.50..=2.00`) for multi-video grids and thumbnails.
    #[must_use]
    pub(crate) fn grid_scale_factor(&self) -> f32 {
        f32::from(self.grid_zoom_percent()) / 100.0
    }

    /// Computes a reactive card width in logical pixels scaled by `thumbnail_scale_percent`.
    #[must_use]
    pub(crate) fn grid_card_width_px(&self, base_px: f32) -> f32 {
        (base_px * self.grid_scale_factor()).clamp(130.0, 640.0)
    }

    /// Adjusts the multi-video grid zoom percentage (`50..=200%`) by `delta_pct` via `Ctrl+=`,
    /// `Ctrl+-`, or `Ctrl+Mouse Wheel` across Subscriptions, Explore, Search, Channels, Hashtags,
    /// and Playlist collections.
    pub(crate) fn adjust_grid_zoom(&self, delta_pct: i16) {
        let next = self.settings.with_untracked(|s| {
            let cur =
                i16::try_from(s.appearance.thumbnail_scale_percent.clamp(50, 200)).unwrap_or(100);
            u16::try_from((cur + delta_pct).clamp(50, 200)).unwrap_or(100)
        });
        self.update_settings(|s| s.appearance.thumbnail_scale_percent = next);
        self.show_transient_toast(
            format!("Grid Zoom: {next}% (Ctrl+0 to reset)"),
            Duration::from_secs(2),
        );
    }

    /// Resets the multi-video grid zoom percentage back to `100%` (`Ctrl+0`).
    pub(crate) fn reset_grid_zoom(&self) {
        self.update_settings(|s| s.appearance.thumbnail_scale_percent = 100);
        self.show_transient_toast("Grid Zoom: 100%", Duration::from_secs(2));
    }

    /// Assigns or clears an optional group badge label on a workspace tab.
    pub(crate) fn set_tab_group(&self, tab_id: &TabId, group: Option<String>) {
        let normalized = group.map(|g| g.trim().to_owned()).filter(|g| !g.is_empty());
        self.tabs.update(|tabs| {
            if let Some(tab) = tabs.iter_mut().find(|t| &t.id == tab_id) {
                tab.group = normalized;
            }
        });
    }

    /// Cycles active tab forward (`forward = true`, `Ctrl+Tab`) or backward (`Ctrl+Shift+Tab`).
    pub(crate) fn cycle_tab(&self, forward: bool) {
        let active_id = self.active_tab_id.get_untracked();
        let next_id = self.tabs.with_untracked(|tabs| {
            if tabs.len() <= 1 {
                return None;
            }
            let idx = tabs.iter().position(|t| t.id == active_id).unwrap_or(0);
            let next = if forward {
                (idx + 1) % tabs.len()
            } else if idx == 0 {
                tabs.len() - 1
            } else {
                idx - 1
            };
            Some(tabs[next].id.clone())
        });
        if let Some(id) = next_id {
            self.active_tab_id.set(id);
        }
    }

    /// Handles an incoming OS `ecclesiatube://` deep link or second-instance CLI URL.
    pub(crate) fn handle_incoming_deep_link(&self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        self.focus_main_window();
        let open_new_tab = self
            .settings
            .with_untracked(|s| s.general.open_deep_links_in_new_tab);
        if let Ok(target) = parse_deep_link(trimmed) {
            match target {
                DeepLinkTarget::Watch {
                    video_id,
                    start_secs,
                } => {
                    if open_new_tab {
                        self.open_tab(AppRoute::Watch(video_id.clone()), None, true);
                    }
                    self.open_watch_by_id(video_id, None, start_secs.unwrap_or(0));
                }
                DeepLinkTarget::Channel(cid) => {
                    if open_new_tab {
                        self.open_tab(AppRoute::Channel(cid.clone()), None, true);
                    }
                    self.open_channel(cid, None);
                }
                DeepLinkTarget::ChannelHandle(handle) => {
                    if open_new_tab {
                        self.open_tab(AppRoute::Search(handle.clone()), None, true);
                    }
                    self.execute_search(&handle);
                }
                DeepLinkTarget::Playlist(pid) => {
                    if open_new_tab {
                        self.open_tab(AppRoute::RemotePlaylist(pid.clone()), None, true);
                    }
                    self.open_remote_playlist(pid);
                }
                DeepLinkTarget::Search(q) => {
                    if open_new_tab {
                        self.open_tab(AppRoute::Search(q.clone()), None, true);
                    }
                    self.execute_search(&q);
                }
                DeepLinkTarget::LocalFile(path) => {
                    self.play_local_file_path(&path);
                }
                DeepLinkTarget::ExternalMediaUrl(url) => {
                    self.open_external_media_url(url);
                }
            }
        }
    }

    /// Launches a second independent Ecclesia Tube desktop window (`--new-window`, `Ctrl+N`).
    pub(crate) fn spawn_new_window(&self) {
        if self.is_in_memory {
            self.status_toast
                .set(Some("New window requested.".to_owned()));
            return;
        }
        match std::env::current_exe() {
            Ok(exe) => {
                if let Err(err) = std::process::Command::new(exe).arg("--new-window").spawn() {
                    self.status_toast
                        .set(Some(format!("Unable to open new window: {err}")));
                }
            }
            Err(err) => {
                self.status_toast
                    .set(Some(format!("Unable to locate executable: {err}")));
            }
        }
    }
}
