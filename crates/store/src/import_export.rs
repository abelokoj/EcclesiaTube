//! Full multi-format library import and export engine (NDJSON/DB, OPML, Takeout CSV/JSON,
//! Portable JSON, and Single-File Full Archive Backup with strict parental-secret redaction).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{Cursor, Read, Write};

use ecclesia_tube_core::{
    AppSettings, ChannelId, FeedKind, FolderId, HistoryEntry, PlaylistEntry, PlaylistId,
    PlaylistSummary, Profile, ProfileId, SavedSearch, SearchHistoryEntry, StudyNoteRecord,
    Subscription, SubscriptionFolder, VideoId, VideoSummary,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::{CompressionMethod, ZipArchive};

use crate::models::{DuplicatePolicy, StoredChannelOverride};
use crate::schema::ALL_CHANNELS_PROFILE_ID;
use crate::{Store, StoreError};

/// Maximum decompressed bytes permitted when restoring a single-file backup archive (64 MiB).
const MAX_BACKUP_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum file entries allowed inside a single-file backup archive.
const MAX_BACKUP_ENTRIES: usize = 64;
/// Maximum entries scanned inside an external YouTube Takeout or FreeShow ZIP archive.
const MAX_EXTERNAL_ZIP_ENTRIES: usize = 1024;
/// Maximum total decompressed text bytes read from an external ZIP archive (128 MiB).
const MAX_EXTERNAL_ZIP_TEXT_BYTES: u64 = 128 * 1024 * 1024;

/// Supported local data import and export formats (competitor-neutral generic names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExchangeFormat {
    /// Newline-delimited JSON database export/import (`.db` / `.ndjson`).
    NdjsonDb,
    /// Standard OPML 2.0 XML subscription tree (`.opml` / `.xml`).
    Opml,
    /// Standard comma-separated Takeout export (`.csv`).
    TakeoutCsv,
    /// Standard JSON Takeout export (`.json`).
    TakeoutJson,
    /// Structured Ecclesia Tube portable JSON document (`.json`).
    PortableJson,
    /// Standard mobile client subscriptions JSON (`{"subscriptions":[{"url":"...","name":"..."}]}`).
    MobileSubscriptionsJson,
    /// Single-file ZIP full backup containing all library tables and redacted `settings.toml`.
    FullArchiveBackup,
}

/// Summary counts returned after executing an import operation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ImportReport {
    /// Profiles created or updated.
    pub profiles_imported: usize,
    /// Subscription folders created or updated.
    pub folders_imported: usize,
    /// Channel subscriptions imported.
    pub subscriptions_imported: usize,
    /// Per-channel override records imported.
    pub overrides_imported: usize,
    /// Playlists created or updated.
    pub playlists_imported: usize,
    /// Playlist video entries added.
    pub playlist_items_imported: usize,
    /// Watch history entries imported.
    pub history_imported: usize,
    /// Search history entries imported.
    pub search_history_imported: usize,
    /// Study notes imported.
    #[serde(default)]
    pub study_notes_imported: usize,
    /// Saved search presets imported.
    #[serde(default)]
    pub saved_searches_imported: usize,
    /// Whether application settings were restored.
    pub settings_imported: bool,
    /// Malformed or unsupported records safely skipped.
    pub skipped_records: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupManifest {
    format: String,
    version: u16,
    exported_at_unix: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct ProfileSubscriptionsSnapshot {
    profile_id: ProfileId,
    subscriptions: Vec<Subscription>,
    folder_memberships: Vec<(ChannelId, Vec<FolderId>)>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PlaylistWithItems {
    summary: PlaylistSummary,
    items: Vec<PlaylistEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PortableSubscriptionsDoc {
    format: String,
    version: u16,
    folders: Vec<SubscriptionFolder>,
    subscriptions: Vec<Subscription>,
    folder_memberships: Vec<(ChannelId, Vec<FolderId>)>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PortablePlaylistsDoc {
    format: String,
    version: u16,
    playlists: Vec<PlaylistWithItems>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PortableHistoryDoc {
    format: String,
    version: u16,
    entries: Vec<HistoryEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PortableSearchHistoryDoc {
    format: String,
    version: u16,
    entries: Vec<SearchHistoryEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct MobileSubscriptionsDoc {
    #[serde(default = "default_mobile_app_version")]
    app_version: String,
    #[serde(default)]
    app_version_int: u32,
    #[serde(default)]
    subscriptions: Vec<MobileSubscriptionItem>,
}

#[derive(Debug, Serialize, Deserialize)]
struct MobileSubscriptionItem {
    #[serde(default)]
    service_id: u32,
    url: String,
    name: String,
}

fn default_mobile_app_version() -> String {
    "1.0.0".to_owned()
}

// Generic NDJSON database record layouts.
#[derive(Debug, Serialize, Deserialize)]
struct NdjsonProfileRecord {
    #[serde(rename = "_id")]
    id: String,
    name: String,
    #[serde(rename = "bgColor", default = "default_badge_color")]
    bg_color: String,
    #[serde(default)]
    subscriptions: Vec<NdjsonSubscriptionItem>,
}

#[derive(Debug, Serialize, Deserialize)]
struct NdjsonSubscriptionItem {
    id: String,
    name: String,
    #[serde(default)]
    thumbnail: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct NdjsonPlaylistRecord {
    #[serde(rename = "_id")]
    id: String,
    #[serde(rename = "playlistName")]
    playlist_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    protected: bool,
    #[serde(rename = "lastUpdatedAt", default)]
    last_updated_at: i64,
    #[serde(default)]
    videos: Vec<NdjsonPlaylistVideo>,
}

#[derive(Debug, Serialize, Deserialize)]
struct NdjsonPlaylistVideo {
    #[serde(rename = "videoId")]
    video_id: String,
    title: String,
    #[serde(default)]
    author: String,
    #[serde(rename = "authorId", default)]
    author_id: String,
    #[serde(rename = "lengthSeconds", default)]
    length_seconds: Option<u64>,
    #[serde(rename = "timeAdded", default)]
    time_added: i64,
    #[serde(rename = "playlistItemId", default)]
    playlist_item_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct NdjsonHistoryRecord {
    #[serde(rename = "videoId")]
    video_id: String,
    title: String,
    #[serde(default)]
    author: String,
    #[serde(rename = "authorId", default)]
    author_id: String,
    #[serde(rename = "lengthSeconds", default)]
    length_seconds: Option<u64>,
    #[serde(rename = "watchProgress", default)]
    watch_progress: u64,
    #[serde(rename = "timeWatched", default)]
    time_watched: i64,
    #[serde(rename = "isLive", default)]
    is_live: bool,
}

fn default_badge_color() -> String {
    "#3B82F6".to_owned()
}

impl Store {
    /// Serializes all configured profiles to pretty JSON for quick local export.
    ///
    /// # Errors
    /// Returns [`StoreError`] if querying or JSON serialization fails.
    pub fn export_profiles_json(&self) -> Result<String, StoreError> {
        let profiles = self.list_profiles()?;
        serde_json::to_string_pretty(&profiles)
            .map_err(|err| StoreError::ImportExport(err.to_string()))
    }

    /// Exports subscriptions (and folders where supported by `format`) for `profile_id`.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] if `format` is `FullArchiveBackup` (use
    /// [`Self::export_full_backup_bytes`]) or serialization fails.
    pub fn export_subscriptions(
        &self,
        profile_id: &ProfileId,
        format: ExchangeFormat,
    ) -> Result<String, StoreError> {
        let subs = self.list_subscriptions(profile_id)?;
        let folders = self.list_folders(profile_id)?;
        match format {
            ExchangeFormat::PortableJson => {
                let mut memberships = Vec::with_capacity(subs.len());
                for sub in &subs {
                    let fids = self.list_channel_folders(profile_id, &sub.channel_id)?;
                    if !fids.is_empty() {
                        memberships.push((sub.channel_id.clone(), fids));
                    }
                }
                let doc = PortableSubscriptionsDoc {
                    format: "ecclesia-tube-subscriptions".to_owned(),
                    version: 1,
                    folders,
                    subscriptions: subs,
                    folder_memberships: memberships,
                };
                serde_json::to_string_pretty(&doc)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))
            }
            ExchangeFormat::NdjsonDb => {
                let profile = self
                    .get_profile(profile_id)?
                    .ok_or_else(|| StoreError::NotFound(format!("profile `{profile_id}`")))?;
                let record = NdjsonProfileRecord {
                    id: profile.id.as_str().to_owned(),
                    name: profile.name,
                    bg_color: profile.badge_color_hex,
                    subscriptions: subs
                        .into_iter()
                        .map(|s| NdjsonSubscriptionItem {
                            id: s.channel_id.into_inner(),
                            name: s.channel_name,
                            thumbnail: s.avatar_url,
                        })
                        .collect(),
                };
                let mut line = serde_json::to_string(&record)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                line.push('\n');
                Ok(line)
            }
            ExchangeFormat::Opml => self.export_subscriptions_opml(profile_id, &subs),
            ExchangeFormat::TakeoutCsv => {
                let mut out = String::from("Channel Id,Channel Url,Channel Title\n");
                for sub in subs {
                    let url = format!("https://www.youtube.com/channel/{}", sub.channel_id);
                    out.push_str(&csv_escape(sub.channel_id.as_str()));
                    out.push(',');
                    out.push_str(&csv_escape(&url));
                    out.push(',');
                    out.push_str(&csv_escape(&sub.channel_name));
                    out.push('\n');
                }
                Ok(out)
            }
            ExchangeFormat::TakeoutJson => {
                let items: Vec<serde_json::Value> = subs
                    .into_iter()
                    .map(|s| {
                        serde_json::json!({
                            "snippet": {
                                "title": s.channel_name,
                                "resourceId": {
                                    "kind": "youtube#channel",
                                    "channelId": s.channel_id.as_str()
                                }
                            }
                        })
                    })
                    .collect();
                serde_json::to_string_pretty(&items)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))
            }
            ExchangeFormat::MobileSubscriptionsJson => {
                let doc = MobileSubscriptionsDoc {
                    app_version: default_mobile_app_version(),
                    app_version_int: 1000,
                    subscriptions: subs
                        .into_iter()
                        .map(|s| MobileSubscriptionItem {
                            service_id: 0,
                            url: format!("https://www.youtube.com/channel/{}", s.channel_id),
                            name: s.channel_name,
                        })
                        .collect(),
                };
                serde_json::to_string_pretty(&doc)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))
            }
            ExchangeFormat::FullArchiveBackup => Err(StoreError::ImportExport(
                "use export_full_backup_bytes for FullArchiveBackup".to_owned(),
            )),
        }
    }

    /// Imports subscriptions (and nested folders where present) into `profile_id`.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] on syntax or format errors.
    pub fn import_subscriptions(
        &self,
        profile_id: &ProfileId,
        format: ExchangeFormat,
        payload: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut report = ImportReport::default();
        match format {
            ExchangeFormat::PortableJson => {
                let doc: PortableSubscriptionsDoc = serde_json::from_str(payload)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                if doc.format != "ecclesia-tube-subscriptions" || doc.version != 1 {
                    return Err(StoreError::ImportExport(format!(
                        "unsupported portable subscriptions format `{}` v{}",
                        doc.format, doc.version
                    )));
                }
                for mut folder in doc.folders {
                    folder.profile_id = profile_id.clone();
                    if self.create_folder(&folder).is_ok() {
                        report.folders_imported += 1;
                    }
                }
                for sub in doc.subscriptions {
                    self.upsert_subscription(profile_id, &sub)?;
                    report.subscriptions_imported += 1;
                }
                for (channel_id, fids) in doc.folder_memberships {
                    for fid in fids {
                        let _ = self.assign_channel_to_folder(profile_id, &channel_id, &fid);
                    }
                }
            }
            ExchangeFormat::NdjsonDb => {
                for line in payload.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    let Ok(record) = serde_json::from_str::<NdjsonProfileRecord>(line) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let target_profile =
                        if record.id == "allChannels" || record.id == ALL_CHANNELS_PROFILE_ID {
                            profile_id.clone()
                        } else if let Ok(pid) = ProfileId::try_new(&record.id) {
                            if self.get_profile(&pid)?.is_none() {
                                self.create_profile(&Profile {
                                    id: pid.clone(),
                                    name: record.name,
                                    badge_color_hex: record.bg_color,
                                    is_all_channels: false,
                                    kind: ecclesia_tube_core::WorkspaceKind::Online,
                                    created_at_unix: now_unix,
                                })?;
                                report.profiles_imported += 1;
                            }
                            pid
                        } else {
                            profile_id.clone()
                        };

                    for item in record.subscriptions {
                        let Ok(channel_id) = ChannelId::try_new(&item.id) else {
                            report.skipped_records += 1;
                            continue;
                        };
                        self.upsert_subscription(
                            &target_profile,
                            &Subscription {
                                channel_id,
                                channel_name: item.name,
                                avatar_url: item.thumbnail,
                                subscriber_count: None,
                                folder_id: None,
                                rss_etag: None,
                                subscribed_at_unix: now_unix,
                            },
                        )?;
                        report.subscriptions_imported += 1;
                    }
                }
            }
            ExchangeFormat::Opml => {
                self.import_subscriptions_opml(profile_id, payload, now_unix, &mut report)?;
            }
            ExchangeFormat::TakeoutCsv => {
                let rows = parse_csv(payload);
                for (idx, row) in rows.iter().enumerate() {
                    if row.is_empty() {
                        continue;
                    }
                    let first = row[0].trim();
                    if idx == 0 && first.eq_ignore_ascii_case("channel id") {
                        continue;
                    }
                    let channel_raw = if !first.is_empty() {
                        first.to_owned()
                    } else if let Some(url) = row.get(1) {
                        extract_channel_id_from_url(url).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let Ok(channel_id) = ChannelId::try_new(&channel_raw) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let name = row
                        .get(2)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(channel_id.as_str())
                        .to_owned();
                    self.upsert_subscription(
                        profile_id,
                        &Subscription {
                            channel_id,
                            channel_name: name,
                            avatar_url: None,
                            subscriber_count: None,
                            folder_id: None,
                            rss_etag: None,
                            subscribed_at_unix: now_unix,
                        },
                    )?;
                    report.subscriptions_imported += 1;
                }
            }
            ExchangeFormat::TakeoutJson => {
                let value: serde_json::Value = serde_json::from_str(payload)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                let items = value
                    .as_array()
                    .or_else(|| {
                        value
                            .get("subscriptions")
                            .and_then(serde_json::Value::as_array)
                    })
                    .ok_or_else(|| {
                        StoreError::ImportExport(
                            "expected JSON array or `{ subscriptions: [...] }`".to_owned(),
                        )
                    })?;
                for item in items {
                    let cid_opt = item
                        .pointer("/snippet/resourceId/channelId")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| item.get("channel_id").and_then(serde_json::Value::as_str))
                        .or_else(|| item.get("id").and_then(serde_json::Value::as_str))
                        .map(str::to_owned)
                        .or_else(|| {
                            item.get("url")
                                .and_then(serde_json::Value::as_str)
                                .and_then(extract_channel_id_from_url)
                        });
                    let Some(cid_raw) = cid_opt else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let Ok(channel_id) = ChannelId::try_new(&cid_raw) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let name = item
                        .pointer("/snippet/title")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| item.get("name").and_then(serde_json::Value::as_str))
                        .or_else(|| item.get("channel_name").and_then(serde_json::Value::as_str))
                        .unwrap_or(channel_id.as_str())
                        .to_owned();
                    self.upsert_subscription(
                        profile_id,
                        &Subscription {
                            channel_id,
                            channel_name: name,
                            avatar_url: None,
                            subscriber_count: None,
                            folder_id: None,
                            rss_etag: None,
                            subscribed_at_unix: now_unix,
                        },
                    )?;
                    report.subscriptions_imported += 1;
                }
            }
            ExchangeFormat::MobileSubscriptionsJson => {
                let doc: MobileSubscriptionsDoc = serde_json::from_str(payload)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                for item in doc.subscriptions {
                    let Some(cid_raw) = extract_channel_id_from_url(&item.url) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let Ok(channel_id) = ChannelId::try_new(&cid_raw) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let trimmed_name = item.name.trim();
                    let channel_name = if trimmed_name.is_empty() {
                        channel_id.as_str().to_owned()
                    } else {
                        trimmed_name.to_owned()
                    };
                    self.upsert_subscription(
                        profile_id,
                        &Subscription {
                            channel_id,
                            channel_name,
                            avatar_url: None,
                            subscriber_count: None,
                            folder_id: None,
                            rss_etag: None,
                            subscribed_at_unix: now_unix,
                        },
                    )?;
                    report.subscriptions_imported += 1;
                }
            }
            ExchangeFormat::FullArchiveBackup => {
                return Err(StoreError::ImportExport(
                    "use import_full_backup_bytes for FullArchiveBackup".to_owned(),
                ));
            }
        }
        Ok(report)
    }

    /// Exports all local playlists and their ordered video entries in `format`.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] if `format` does not support playlists or serialization fails.
    pub fn export_playlists(&self, format: ExchangeFormat) -> Result<String, StoreError> {
        let summaries = self.list_playlists()?;
        let mut bundles = Vec::with_capacity(summaries.len());
        for summary in summaries {
            let items = self.list_playlist_items(&summary.id)?;
            bundles.push(PlaylistWithItems { summary, items });
        }

        match format {
            ExchangeFormat::PortableJson | ExchangeFormat::TakeoutJson => {
                let doc = PortablePlaylistsDoc {
                    format: "ecclesia-tube-playlists".to_owned(),
                    version: 1,
                    playlists: bundles,
                };
                serde_json::to_string_pretty(&doc)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))
            }
            ExchangeFormat::NdjsonDb => {
                let mut out = String::new();
                for bundle in bundles {
                    let rec = NdjsonPlaylistRecord {
                        id: bundle.summary.id.into_inner(),
                        playlist_name: bundle.summary.title,
                        description: bundle.summary.description,
                        protected: bundle.summary.is_protected,
                        last_updated_at: bundle.summary.updated_at_unix,
                        videos: bundle
                            .items
                            .into_iter()
                            .map(|e| NdjsonPlaylistVideo {
                                video_id: e.video.id.into_inner(),
                                title: e.video.title,
                                author: e.video.channel_name,
                                author_id: e.video.channel_id.into_inner(),
                                length_seconds: e.video.duration_secs,
                                time_added: e.added_at_unix,
                                playlist_item_id: Some(e.entry_id),
                            })
                            .collect(),
                    };
                    let line = serde_json::to_string(&rec)
                        .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                    out.push_str(&line);
                    out.push('\n');
                }
                Ok(out)
            }
            ExchangeFormat::TakeoutCsv => {
                const HEADER: &str = "Playlist Id,Playlist Title,Video ID,Video Title,Channel Id,Channel Name,Added At\n";
                let mut out = String::from(HEADER);
                for bundle in bundles {
                    for entry in bundle.items {
                        out.push_str(&csv_escape(bundle.summary.id.as_str()));
                        out.push(',');
                        out.push_str(&csv_escape(&bundle.summary.title));
                        out.push(',');
                        out.push_str(&csv_escape(entry.video.id.as_str()));
                        out.push(',');
                        out.push_str(&csv_escape(&entry.video.title));
                        out.push(',');
                        out.push_str(&csv_escape(entry.video.channel_id.as_str()));
                        out.push(',');
                        out.push_str(&csv_escape(&entry.video.channel_name));
                        out.push(',');
                        out.push_str(&entry.added_at_unix.to_string());
                        out.push('\n');
                    }
                }
                Ok(out)
            }
            ExchangeFormat::Opml
            | ExchangeFormat::MobileSubscriptionsJson
            | ExchangeFormat::FullArchiveBackup => Err(StoreError::ImportExport(format!(
                "format `{format:?}` is unsupported for playlists"
            ))),
        }
    }

    /// Imports playlists and their ordered video entries from `payload`.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] on malformed input or unsupported format.
    pub fn import_playlists(
        &self,
        format: ExchangeFormat,
        payload: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut report = ImportReport::default();
        match format {
            ExchangeFormat::PortableJson | ExchangeFormat::TakeoutJson => {
                let doc: PortablePlaylistsDoc = serde_json::from_str(payload)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                if doc.format != "ecclesia-tube-playlists" || doc.version != 1 {
                    return Err(StoreError::ImportExport(format!(
                        "unsupported portable playlists format `{}` v{}",
                        doc.format, doc.version
                    )));
                }
                for bundle in doc.playlists {
                    if self.get_playlist(&bundle.summary.id)?.is_none() {
                        self.create_playlist(&bundle.summary)?;
                        report.playlists_imported += 1;
                    }
                    for item in bundle.items {
                        if self.add_playlist_item(
                            &bundle.summary.id,
                            &item,
                            DuplicatePolicy::SkipIfPresent,
                        )? {
                            report.playlist_items_imported += 1;
                        }
                    }
                }
            }
            ExchangeFormat::NdjsonDb => {
                for line in payload.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    let Ok(rec) = serde_json::from_str::<NdjsonPlaylistRecord>(line) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let Ok(pid) = PlaylistId::try_new(&rec.id) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    if self.get_playlist(&pid)?.is_none() {
                        self.create_playlist(&PlaylistSummary {
                            id: pid.clone(),
                            title: rec.playlist_name,
                            description: rec.description,
                            item_count: 0,
                            thumbnail_url: None,
                            is_local: true,
                            is_protected: rec.protected,
                            updated_at_unix: if rec.last_updated_at > 0 {
                                rec.last_updated_at
                            } else {
                                now_unix
                            },
                        })?;
                        report.playlists_imported += 1;
                    }
                    for (idx, v) in rec.videos.into_iter().enumerate() {
                        let Ok(video_id) = VideoId::try_new(&v.video_id) else {
                            report.skipped_records += 1;
                            continue;
                        };
                        let channel_id = match ChannelId::try_new(&v.author_id) {
                            Ok(id) => id,
                            Err(_) => fallback_channel_id()?,
                        };
                        let entry = PlaylistEntry {
                            entry_id: v.playlist_item_id.unwrap_or_else(|| {
                                format!("ndjson-{}-{idx}-{}", pid.as_str(), video_id.as_str())
                            }),
                            video: VideoSummary {
                                id: video_id,
                                title: v.title,
                                channel_id,
                                channel_name: v.author,
                                duration_secs: v.length_seconds,
                                view_count: None,
                                published_unix: None,
                                thumbnail_url: None,
                                kind: FeedKind::Videos,
                                is_live: false,
                                is_upcoming: false,
                            },
                            position: idx,
                            added_at_unix: if v.time_added > 0 {
                                v.time_added
                            } else {
                                now_unix
                            },
                        };
                        if self.add_playlist_item(&pid, &entry, DuplicatePolicy::SkipIfPresent)? {
                            report.playlist_items_imported += 1;
                        }
                    }
                }
            }
            ExchangeFormat::TakeoutCsv => {
                let sub = self.import_takeout_playlist_csv(None, payload, now_unix)?;
                merge_import_report(&mut report, sub);
            }
            ExchangeFormat::Opml
            | ExchangeFormat::MobileSubscriptionsJson
            | ExchangeFormat::FullArchiveBackup => {
                return Err(StoreError::ImportExport(format!(
                    "format `{format:?}` is unsupported for playlists"
                )));
            }
        }
        Ok(report)
    }

    /// Exports local Watch History entries in `format`.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] if `format` is unsupported or serialization fails.
    pub fn export_history(&self, format: ExchangeFormat) -> Result<String, StoreError> {
        let entries = self.list_history(None, 100_000, 0)?;
        match format {
            ExchangeFormat::PortableJson => {
                let doc = PortableHistoryDoc {
                    format: "ecclesia-tube-history".to_owned(),
                    version: 1,
                    entries,
                };
                serde_json::to_string_pretty(&doc)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))
            }
            ExchangeFormat::NdjsonDb => {
                let mut out = String::new();
                for entry in entries {
                    let rec = NdjsonHistoryRecord {
                        video_id: entry.video.id.into_inner(),
                        title: entry.video.title,
                        author: entry.video.channel_name,
                        author_id: entry.video.channel_id.into_inner(),
                        length_seconds: entry.video.duration_secs,
                        watch_progress: entry.progress_secs,
                        time_watched: entry.watched_at_unix,
                        is_live: entry.video.is_live,
                    };
                    let line = serde_json::to_string(&rec)
                        .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                    out.push_str(&line);
                    out.push('\n');
                }
                Ok(out)
            }
            ExchangeFormat::TakeoutJson => {
                let arr: Vec<serde_json::Value> = entries
                    .into_iter()
                    .map(|e| {
                        serde_json::json!({
                            "title": format!("Watched {}", e.video.title),
                            "titleUrl": format!("https://www.youtube.com/watch?v={}", e.video.id),
                            "subtitles": [{
                                "name": e.video.channel_name,
                                "url": format!("https://www.youtube.com/channel/{}", e.video.channel_id),
                            }],
                            "watchedAtUnix": e.watched_at_unix,
                            "progressSecs": e.progress_secs,
                        })
                    })
                    .collect();
                serde_json::to_string_pretty(&arr)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))
            }
            ExchangeFormat::Opml
            | ExchangeFormat::TakeoutCsv
            | ExchangeFormat::MobileSubscriptionsJson
            | ExchangeFormat::FullArchiveBackup => Err(StoreError::ImportExport(format!(
                "format `{format:?}` is unsupported for history"
            ))),
        }
    }

    /// Imports Watch History entries from `payload`.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] on parse failure or unsupported format.
    pub fn import_history(
        &self,
        format: ExchangeFormat,
        payload: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut report = ImportReport::default();
        match format {
            ExchangeFormat::PortableJson => {
                let doc: PortableHistoryDoc = serde_json::from_str(payload)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                if doc.format != "ecclesia-tube-history" || doc.version != 1 {
                    return Err(StoreError::ImportExport(format!(
                        "unsupported portable history format `{}` v{}",
                        doc.format, doc.version
                    )));
                }
                for entry in doc.entries {
                    self.record_watch_history(&entry)?;
                    report.history_imported += 1;
                }
            }
            ExchangeFormat::NdjsonDb => {
                for line in payload.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    let Ok(rec) = serde_json::from_str::<NdjsonHistoryRecord>(line) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let Ok(video_id) = VideoId::try_new(&rec.video_id) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let channel_id = match ChannelId::try_new(&rec.author_id) {
                        Ok(id) => id,
                        Err(_) => fallback_channel_id()?,
                    };
                    self.record_watch_history(&HistoryEntry {
                        video: VideoSummary {
                            id: video_id,
                            title: rec.title,
                            channel_id,
                            channel_name: rec.author,
                            duration_secs: rec.length_seconds,
                            view_count: None,
                            published_unix: None,
                            thumbnail_url: None,
                            kind: if rec.is_live {
                                FeedKind::Live
                            } else {
                                FeedKind::Videos
                            },
                            is_live: rec.is_live,
                            is_upcoming: false,
                        },
                        progress_secs: rec.watch_progress,
                        watched_at_unix: if rec.time_watched > 0 {
                            rec.time_watched
                        } else {
                            now_unix
                        },
                        last_playlist_id: None,
                    })?;
                    report.history_imported += 1;
                }
            }
            ExchangeFormat::TakeoutJson => {
                let value: serde_json::Value = serde_json::from_str(payload)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                let arr = value.as_array().ok_or_else(|| {
                    StoreError::ImportExport("expected JSON array for Takeout history".to_owned())
                })?;
                for item in arr {
                    let Some(url) = item.get("titleUrl").and_then(serde_json::Value::as_str) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let Some(vid_raw) = extract_video_id_from_url(url) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let Ok(video_id) = VideoId::try_new(&vid_raw) else {
                        report.skipped_records += 1;
                        continue;
                    };
                    let raw_title = item
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(video_id.as_str());
                    let title = raw_title
                        .strip_prefix("Watched ")
                        .unwrap_or(raw_title)
                        .to_owned();
                    let channel_name = item
                        .pointer("/subtitles/0/name")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("Unknown Channel")
                        .to_owned();
                    let channel_id = match item
                        .pointer("/subtitles/0/url")
                        .and_then(serde_json::Value::as_str)
                        .and_then(extract_channel_id_from_url)
                        .and_then(|cid| ChannelId::try_new(&cid).ok())
                    {
                        Some(id) => id,
                        None => fallback_channel_id()?,
                    };
                    let watched_at = item
                        .get("watchedAtUnix")
                        .and_then(serde_json::Value::as_i64)
                        .or_else(|| {
                            item.get("time")
                                .and_then(serde_json::Value::as_str)
                                .and_then(parse_iso8601_unix)
                        })
                        .unwrap_or(now_unix);
                    let progress = item
                        .get("progressSecs")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0);
                    let thumb = Some(format!(
                        "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                        video_id.as_str()
                    ));
                    self.record_watch_history(&HistoryEntry {
                        video: VideoSummary {
                            id: video_id,
                            title,
                            channel_id,
                            channel_name,
                            duration_secs: None,
                            view_count: None,
                            published_unix: None,
                            thumbnail_url: thumb,
                            kind: FeedKind::Videos,
                            is_live: false,
                            is_upcoming: false,
                        },
                        progress_secs: progress,
                        watched_at_unix: watched_at,
                        last_playlist_id: None,
                    })?;
                    report.history_imported += 1;
                }
            }
            ExchangeFormat::Opml
            | ExchangeFormat::TakeoutCsv
            | ExchangeFormat::MobileSubscriptionsJson
            | ExchangeFormat::FullArchiveBackup => {
                return Err(StoreError::ImportExport(format!(
                    "format `{format:?}` is unsupported for history"
                )));
            }
        }
        Ok(report)
    }

    /// Exports a single playlist's entries as a plain-text newline-separated URL list (`.txt`).
    ///
    /// # Errors
    /// Returns [`StoreError::NotFound`] if `playlist_id` does not exist or on SQLite failure.
    pub fn export_playlist_url_list(&self, playlist_id: &PlaylistId) -> Result<String, StoreError> {
        if self.get_playlist(playlist_id)?.is_none() {
            return Err(StoreError::NotFound(format!(
                "playlist `{playlist_id}` not found"
            )));
        }
        let items = self.list_playlist_items(playlist_id)?;
        let mut out = String::with_capacity(items.len() * 46);
        for item in items {
            let _ = writeln!(out, "https://www.youtube.com/watch?v={}", item.video.id);
        }
        Ok(out)
    }

    /// Imports video URLs or bare video IDs from a plain-text newline-separated list into `playlist_id`.
    ///
    /// Lines starting with `#` and blank lines are ignored safely.
    ///
    /// # Errors
    /// Returns [`StoreError::NotFound`] if `playlist_id` does not exist or on SQLite failure.
    pub fn import_playlist_url_list(
        &self,
        playlist_id: &PlaylistId,
        payload: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        if self.get_playlist(playlist_id)?.is_none() {
            return Err(StoreError::NotFound(format!(
                "playlist `{playlist_id}` not found"
            )));
        }
        let mut report = ImportReport::default();
        for (idx, raw_line) in payload.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let extracted = extract_video_id_from_url(line).or_else(|| {
                if !line.contains("://") && !line.contains('/') {
                    Some(line.to_owned())
                } else {
                    None
                }
            });
            let Some(vid_raw) = extracted else {
                report.skipped_records += 1;
                continue;
            };
            let Ok(video_id) = VideoId::try_new(&vid_raw) else {
                report.skipped_records += 1;
                continue;
            };
            let channel_id = fallback_channel_id()?;
            let entry = PlaylistEntry {
                entry_id: format!("txt-{}-{idx}-{}", playlist_id.as_str(), video_id.as_str()),
                video: VideoSummary {
                    id: video_id.clone(),
                    title: video_id.into_inner(),
                    channel_id,
                    channel_name: "Unknown Channel".to_owned(),
                    duration_secs: None,
                    view_count: None,
                    published_unix: None,
                    thumbnail_url: None,
                    kind: FeedKind::Videos,
                    is_live: false,
                    is_upcoming: false,
                },
                position: idx,
                added_at_unix: now_unix,
            };
            if self.add_playlist_item(playlist_id, &entry, DuplicatePolicy::SkipIfPresent)? {
                report.playlist_items_imported += 1;
            }
        }
        Ok(report)
    }

    /// Exports local search query history as a structured portable JSON document.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query or JSON serialization failure.
    pub fn export_search_history_json(&self) -> Result<String, StoreError> {
        let entries = self.list_search_history(None, 100_000)?;
        let doc = PortableSearchHistoryDoc {
            format: "ecclesia-tube-search-history".to_owned(),
            version: 1,
            entries,
        };
        serde_json::to_string_pretty(&doc).map_err(|err| StoreError::ImportExport(err.to_string()))
    }

    /// Imports search query history from Ecclesia portable JSON, plain JSON arrays, or Takeout
    /// search-history JSON exports (`"Searched for ..."`).
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] on invalid JSON syntax or unsupported document shape.
    pub fn import_search_history_json(
        &self,
        payload: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let value: serde_json::Value = serde_json::from_str(payload)
            .map_err(|err| StoreError::ImportExport(err.to_string()))?;
        let mut report = ImportReport::default();

        let entries: &[serde_json::Value] = if let Some(arr) = value.as_array() {
            arr.as_slice()
        } else if let Some(obj) = value.as_object() {
            if let Some(fmt) = obj.get("format").and_then(serde_json::Value::as_str)
                && fmt != "ecclesia-tube-search-history"
            {
                return Err(StoreError::ImportExport(format!(
                    "unsupported search history format `{fmt}`"
                )));
            }
            obj.get("entries")
                .and_then(serde_json::Value::as_array)
                .map(Vec::as_slice)
                .ok_or_else(|| {
                    StoreError::ImportExport(
                        "expected JSON array or `{ entries: [...] }` for search history".to_owned(),
                    )
                })?
        } else {
            return Err(StoreError::ImportExport(
                "expected JSON array or object for search history".to_owned(),
            ));
        };

        for item in entries {
            let (raw_query, ts) = match item {
                serde_json::Value::String(s) => (Some(s.as_str()), now_unix),
                serde_json::Value::Object(map) => {
                    let query = map
                        .get("query")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| {
                            map.get("title")
                                .and_then(serde_json::Value::as_str)
                                .map(|t| t.strip_prefix("Searched for ").unwrap_or(t))
                        });
                    let updated = map
                        .get("updated_at_unix")
                        .and_then(serde_json::Value::as_i64)
                        .or_else(|| {
                            map.get("time")
                                .and_then(serde_json::Value::as_str)
                                .and_then(parse_iso8601_unix)
                        })
                        .unwrap_or(now_unix);
                    (query, updated)
                }
                _ => (None, now_unix),
            };
            let Some(trimmed) = raw_query.map(str::trim).filter(|q| !q.is_empty()) else {
                report.skipped_records += 1;
                continue;
            };
            self.record_search_query(trimmed, ts)?;
            report.search_history_imported += 1;
        }
        Ok(report)
    }

    /// Exports a single-file ZIP full backup containing profiles, nested folders, subscriptions,
    /// per-channel overrides, playlists, history, search history, and redacted `settings.toml`.
    ///
    /// Strictly redacts parental lock passphrase hashes (`parental_lock` table is NEVER exported)
    /// and proxy passwords.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query, serialization, or ZIP archive writing failure.
    pub fn export_full_backup_bytes(&self, now_unix: i64) -> Result<Vec<u8>, StoreError> {
        let profiles = self.list_profiles()?;
        let mut all_folders = Vec::new();
        let mut sub_snapshots = Vec::new();
        for profile in &profiles {
            let folders = self.list_folders(&profile.id)?;
            all_folders.extend(folders);
            let subs = self.list_subscriptions(&profile.id)?;
            let mut memberships = Vec::new();
            for sub in &subs {
                let fids = self.list_channel_folders(&profile.id, &sub.channel_id)?;
                if !fids.is_empty() {
                    memberships.push((sub.channel_id.clone(), fids));
                }
            }
            sub_snapshots.push(ProfileSubscriptionsSnapshot {
                profile_id: profile.id.clone(),
                subscriptions: subs,
                folder_memberships: memberships,
            });
        }
        let overrides = self.list_channel_overrides()?;
        let playlist_summaries = self.list_playlists()?;
        let mut playlists = Vec::with_capacity(playlist_summaries.len());
        for summary in playlist_summaries {
            let items = self.list_playlist_items(&summary.id)?;
            playlists.push(PlaylistWithItems { summary, items });
        }
        let history = self.list_history(None, 1_000_000, 0)?;
        let search_history = self.list_search_history(None, 100_000)?;
        let study_notes = self.list_study_notes(None)?;
        let saved_searches = self.list_saved_searches()?;
        let redacted_settings_toml = self
            .load_settings()?
            .export_redacted_toml()
            .map_err(|err| StoreError::ImportExport(err.to_string()))?;

        let manifest = BackupManifest {
            format: "ecclesia-tube-full-backup".to_owned(),
            version: 1,
            exported_at_unix: now_unix,
        };

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

            write_zip_json(&mut writer, "manifest.json", &manifest, opts)?;
            write_zip_json(&mut writer, "profiles.json", &profiles, opts)?;
            write_zip_json(&mut writer, "folders.json", &all_folders, opts)?;
            write_zip_json(&mut writer, "subscriptions.json", &sub_snapshots, opts)?;
            write_zip_json(&mut writer, "channel_overrides.json", &overrides, opts)?;
            write_zip_json(&mut writer, "playlists.json", &playlists, opts)?;
            write_zip_json(&mut writer, "history.json", &history, opts)?;
            write_zip_json(&mut writer, "search_history.json", &search_history, opts)?;
            write_zip_json(&mut writer, "study_notes.json", &study_notes, opts)?;
            write_zip_json(&mut writer, "saved_searches.json", &saved_searches, opts)?;

            writer
                .start_file("settings.toml", opts)
                .map_err(|err| StoreError::ImportExport(err.to_string()))?;
            writer
                .write_all(redacted_settings_toml.as_bytes())
                .map_err(|err| StoreError::Io(err.to_string()))?;
            writer
                .finish()
                .map_err(|err| StoreError::ImportExport(err.to_string()))?;
        }
        Ok(cursor.into_inner())
    }

    /// Restores a single-file ZIP full backup produced by [`Self::export_full_backup_bytes`].
    ///
    /// Validates ZIP safety bounds and never overwrites local parental passphrase credentials.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] if the archive is malformed, unsafe, or unsupported.
    pub fn import_full_backup_bytes(
        &self,
        archive_bytes: &[u8],
    ) -> Result<ImportReport, StoreError> {
        let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
            .map_err(|err| StoreError::ImportExport(err.to_string()))?;
        if archive.len() > MAX_BACKUP_ENTRIES {
            return Err(StoreError::ImportExport(
                "backup archive contains too many entries".to_owned(),
            ));
        }

        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut total_bytes = 0u64;
        for idx in 0..archive.len() {
            let mut entry = archive
                .by_index(idx)
                .map_err(|err| StoreError::ImportExport(err.to_string()))?;
            let name = entry
                .name()
                .map_err(|err| StoreError::ImportExport(err.to_string()))?
                .into_owned();
            if name.contains("..") || name.starts_with('/') || name.contains('\\') {
                return Err(StoreError::ImportExport(format!(
                    "unsafe backup archive entry name: {name}"
                )));
            }
            total_bytes = total_bytes.saturating_add(entry.size());
            if total_bytes > MAX_BACKUP_ARCHIVE_BYTES {
                return Err(StoreError::ImportExport(
                    "backup archive exceeds maximum safe uncompressed size".to_owned(),
                ));
            }
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|err| StoreError::Io(err.to_string()))?;
            files.insert(name, buf);
        }

        let manifest: BackupManifest = parse_backup_json(&files, "manifest.json")?;
        if manifest.format != "ecclesia-tube-full-backup"
            || manifest.version != 1
            || manifest.exported_at_unix < 0
        {
            return Err(StoreError::ImportExport(format!(
                "unsupported backup manifest format `{}` v{} (ts {})",
                manifest.format, manifest.version, manifest.exported_at_unix
            )));
        }

        let mut report = ImportReport::default();

        if files.contains_key("profiles.json") {
            let profiles: Vec<Profile> = parse_backup_json(&files, "profiles.json")?;
            for profile in profiles {
                if self.get_profile(&profile.id)?.is_none() {
                    self.create_profile(&profile)?;
                    report.profiles_imported += 1;
                }
            }
        }

        if files.contains_key("folders.json") {
            let mut folders: Vec<SubscriptionFolder> = parse_backup_json(&files, "folders.json")?;
            // Insert parents before children using topological passes.
            let mut inserted = 0usize;
            for _ in 0..=folders.len() {
                let mut progress = false;
                let mut remaining = Vec::new();
                for folder in folders {
                    match self.create_folder(&folder) {
                        Ok(()) => {
                            inserted += 1;
                            progress = true;
                        }
                        Err(_) => remaining.push(folder),
                    }
                }
                folders = remaining;
                if !progress || folders.is_empty() {
                    break;
                }
            }
            report.folders_imported = inserted;
        }

        if files.contains_key("subscriptions.json") {
            let snaps: Vec<ProfileSubscriptionsSnapshot> =
                parse_backup_json(&files, "subscriptions.json")?;
            for snap in snaps {
                for sub in snap.subscriptions {
                    self.upsert_subscription(&snap.profile_id, &sub)?;
                    report.subscriptions_imported += 1;
                }
                for (cid, fids) in snap.folder_memberships {
                    for fid in fids {
                        let _ = self.assign_channel_to_folder(&snap.profile_id, &cid, &fid);
                    }
                }
            }
        }

        if files.contains_key("channel_overrides.json") {
            let overrides: Vec<StoredChannelOverride> =
                parse_backup_json(&files, "channel_overrides.json")?;
            for ov in overrides {
                self.set_channel_override(&ov)?;
                report.overrides_imported += 1;
            }
        }

        if files.contains_key("playlists.json") {
            let playlists: Vec<PlaylistWithItems> = parse_backup_json(&files, "playlists.json")?;
            for bundle in playlists {
                if self.get_playlist(&bundle.summary.id)?.is_none() {
                    self.create_playlist(&bundle.summary)?;
                    report.playlists_imported += 1;
                }
                for item in bundle.items {
                    if self.add_playlist_item(
                        &bundle.summary.id,
                        &item,
                        DuplicatePolicy::SkipIfPresent,
                    )? {
                        report.playlist_items_imported += 1;
                    }
                }
            }
        }

        if files.contains_key("history.json") {
            let history: Vec<HistoryEntry> = parse_backup_json(&files, "history.json")?;
            for entry in history {
                self.record_watch_history(&entry)?;
                report.history_imported += 1;
            }
        }

        if files.contains_key("search_history.json") {
            let queries: Vec<SearchHistoryEntry> =
                parse_backup_json(&files, "search_history.json")?;
            for q in queries {
                self.record_search_query(&q.query, q.updated_at_unix)?;
                report.search_history_imported += 1;
            }
        }

        if files.contains_key("study_notes.json") {
            let notes: Vec<StudyNoteRecord> = parse_backup_json(&files, "study_notes.json")?;
            for note in notes {
                self.upsert_study_note(&note)?;
                report.study_notes_imported += 1;
            }
        }

        if files.contains_key("saved_searches.json") {
            let saved: Vec<SavedSearch> = parse_backup_json(&files, "saved_searches.json")?;
            for item in saved {
                self.save_search(&item)?;
                report.saved_searches_imported += 1;
            }
        }

        if let Some(raw_toml) = files.get("settings.toml") {
            let text = std::str::from_utf8(raw_toml)
                .map_err(|err| StoreError::ImportExport(err.to_string()))?;
            let settings = AppSettings::from_toml_str(text)
                .map_err(|err| StoreError::ImportExport(err.to_string()))?;
            self.save_settings(&settings)?;
            report.settings_imported = true;
        }

        Ok(report)
    }

    /// Imports a YouTube Takeout playlist CSV (both 2-column `Video ID,Playlist Video Creation Timestamp`
    /// and 7-column Ecclesia CSV), optionally naming the created playlist from `playlist_title`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite or identifier error.
    pub fn import_takeout_playlist_csv(
        &self,
        playlist_title: Option<&str>,
        payload: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut report = ImportReport::default();
        let rows = parse_csv(payload);
        let mut created_ids: BTreeMap<String, PlaylistId> = BTreeMap::new();
        let default_title = playlist_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Imported Playlist")
            .to_owned();
        let default_pid = slugify_playlist_id("yt-takeout", &default_title)?;

        for (idx, row) in rows.iter().enumerate() {
            if row.is_empty() {
                continue;
            }
            let col0 = row[0].trim().trim_start_matches('\u{feff}');
            if col0.is_empty() {
                continue;
            }
            if idx == 0
                && (col0.eq_ignore_ascii_case("playlist id")
                    || col0.eq_ignore_ascii_case("video id")
                    || col0.eq_ignore_ascii_case("video url"))
            {
                continue;
            }
            // Support both Ecclesia 7-column playlist CSV and Google Takeout 2-column CSV
            // (`Video ID,Playlist Video Creation Timestamp`).
            let (pid, pl_title, vid_raw, v_title, cid_raw, cname, added_at) = if row.len() >= 7 {
                let Ok(pid) = PlaylistId::try_new(col0) else {
                    report.skipped_records += 1;
                    continue;
                };
                (
                    pid,
                    row[1].trim().to_owned(),
                    row[2].trim().to_owned(),
                    row[3].trim().to_owned(),
                    row[4].trim().to_owned(),
                    row[5].trim().to_owned(),
                    row[6]
                        .trim()
                        .parse::<i64>()
                        .ok()
                        .or_else(|| parse_iso8601_unix(row[6].trim()))
                        .unwrap_or(now_unix),
                )
            } else {
                let raw_vid = extract_video_id_from_url(col0).unwrap_or_else(|| col0.to_owned());
                let added = row
                    .get(1)
                    .map(|s| s.trim())
                    .and_then(|s| s.parse::<i64>().ok().or_else(|| parse_iso8601_unix(s)))
                    .unwrap_or(now_unix);
                (
                    default_pid.clone(),
                    default_title.clone(),
                    raw_vid.clone(),
                    raw_vid,
                    "unknown-channel".to_owned(),
                    "Unknown Channel".to_owned(),
                    added,
                )
            };

            let Ok(video_id) = VideoId::try_new(&vid_raw) else {
                report.skipped_records += 1;
                continue;
            };
            let thumb = Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                video_id.as_str()
            ));
            if !created_ids.contains_key(pid.as_str()) {
                if self.get_playlist(&pid)?.is_none() {
                    self.create_playlist(&PlaylistSummary {
                        id: pid.clone(),
                        title: pl_title,
                        description: "Imported from YouTube export.".to_owned(),
                        item_count: 0,
                        thumbnail_url: thumb.clone(),
                        is_local: true,
                        is_protected: false,
                        updated_at_unix: now_unix,
                    })?;
                    report.playlists_imported += 1;
                }
                created_ids.insert(pid.as_str().to_owned(), pid.clone());
            }
            let channel_id = match ChannelId::try_new(&cid_raw) {
                Ok(id) => id,
                Err(_) => fallback_channel_id()?,
            };
            let entry = PlaylistEntry {
                entry_id: format!("csv-{}-{idx}-{}", pid.as_str(), video_id.as_str()),
                video: VideoSummary {
                    id: video_id,
                    title: v_title,
                    channel_id,
                    channel_name: cname,
                    duration_secs: None,
                    view_count: None,
                    published_unix: None,
                    thumbnail_url: thumb,
                    kind: FeedKind::Videos,
                    is_live: false,
                    is_upcoming: false,
                },
                position: idx,
                added_at_unix: added_at,
            };
            if self.add_playlist_item(&pid, &entry, DuplicatePolicy::SkipIfPresent)? {
                report.playlist_items_imported += 1;
            }
        }
        Ok(report)
    }

    /// Imports Google Takeout's default HTML `watch-history.html` file cleanly without external
    /// HTML parser dependencies.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite error.
    pub fn import_watch_history_html(
        &self,
        html: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut report = ImportReport::default();
        let mut rest = html;
        let mut seq = 0i64;
        while let Some(href_pos) = rest.find("href=\"") {
            let after_href = &rest[href_pos + 6..];
            let Some(quote_end) = after_href.find('"') else {
                break;
            };
            let url = &after_href[..quote_end];
            let after_url = &after_href[quote_end + 1..];
            if let Some(vid_raw) = extract_video_id_from_url(url)
                && let Ok(video_id) = VideoId::try_new(&vid_raw)
            {
                let title = if let Some(gt) = after_url.find('>') {
                    let body = &after_url[gt + 1..];
                    if let Some(close) = body.find("</a>") {
                        let decoded = decode_basic_html_entities(body[..close].trim());
                        if decoded.is_empty() || decoded.starts_with("http") {
                            video_id.as_str().to_owned()
                        } else {
                            decoded
                        }
                    } else {
                        video_id.as_str().to_owned()
                    }
                } else {
                    video_id.as_str().to_owned()
                };
                let channel_id = fallback_channel_id()?;
                let thumb = Some(format!(
                    "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                    video_id.as_str()
                ));
                self.record_watch_history(&HistoryEntry {
                    video: VideoSummary {
                        id: video_id,
                        title,
                        channel_id,
                        channel_name: "YouTube".to_owned(),
                        duration_secs: None,
                        view_count: None,
                        published_unix: None,
                        thumbnail_url: thumb,
                        kind: FeedKind::Videos,
                        is_live: false,
                        is_upcoming: false,
                    },
                    progress_secs: 0,
                    watched_at_unix: now_unix.saturating_sub(seq),
                    last_playlist_id: None,
                })?;
                seq += 1;
                report.history_imported += 1;
            }
            rest = after_url;
        }
        Ok(report)
    }

    /// Auto-detects and imports newline-delimited JSON (`.db` / `.ndjson`) backup files containing
    /// profiles/subscriptions, playlists, watch history, or mixed records.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite error.
    pub fn import_auto_ndjson_db(
        &self,
        profile_id: &ProfileId,
        payload: &str,
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut sub_lines = String::new();
        let mut pl_lines = String::new();
        let mut hist_lines = String::new();
        let mut skipped = 0usize;

        for line in payload.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
                skipped += 1;
                continue;
            };
            if val.get("playlistName").is_some() {
                pl_lines.push_str(line);
                pl_lines.push('\n');
            } else if val.get("subscriptions").is_some() {
                sub_lines.push_str(line);
                sub_lines.push('\n');
            } else if val.get("videoId").is_some() {
                hist_lines.push_str(line);
                hist_lines.push('\n');
            } else {
                skipped += 1;
            }
        }

        let mut report = ImportReport {
            skipped_records: skipped,
            ..ImportReport::default()
        };
        if !sub_lines.is_empty() {
            merge_import_report(
                &mut report,
                self.import_subscriptions(
                    profile_id,
                    ExchangeFormat::NdjsonDb,
                    &sub_lines,
                    now_unix,
                )?,
            );
        }
        if !pl_lines.is_empty() {
            merge_import_report(
                &mut report,
                self.import_playlists(ExchangeFormat::NdjsonDb, &pl_lines, now_unix)?,
            );
        }
        if !hist_lines.is_empty() {
            merge_import_report(
                &mut report,
                self.import_history(ExchangeFormat::NdjsonDb, &hist_lines, now_unix)?,
            );
        }
        Ok(report)
    }

    /// Universal YouTube / Google Takeout importer supporting full Takeout `.zip` archives as well
    /// as individual `subscriptions.csv`, playlist `.csv`, `watch-history.json`, `watch-history.html`,
    /// `search-history.json`, `.opml`/`.xml`, and `.db`/`.ndjson` files.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] if the file is unreadable, unsafe, or unsupported.
    pub fn import_youtube_export_bytes(
        &self,
        profile_id: &ProfileId,
        file_name: &str,
        bytes: &[u8],
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let lower_name = file_name.to_ascii_lowercase();
        let is_zip = bytes.len() >= 4 && &bytes[..4] == b"PK\x03\x04";
        if is_zip || lower_name.ends_with(".zip") {
            return self.import_youtube_takeout_zip(profile_id, bytes, now_unix);
        }

        let text = std::str::from_utf8(bytes)
            .map_err(|err| StoreError::ImportExport(format!("file is not valid UTF-8: {err}")))?;
        let trimmed = text.trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() {
            return Err(StoreError::ImportExport(
                "selected YouTube export file is empty".to_owned(),
            ));
        }

        if lower_name.ends_with(".opml")
            || lower_name.ends_with(".xml")
            || trimmed.starts_with("<?xml")
            || trimmed.starts_with("<opml")
        {
            return self.import_subscriptions(profile_id, ExchangeFormat::Opml, trimmed, now_unix);
        }
        if lower_name.ends_with(".html")
            || lower_name.ends_with(".htm")
            || trimmed.starts_with("<!DOCTYPE")
            || trimmed.starts_with("<html")
        {
            return self.import_watch_history_html(trimmed, now_unix);
        }
        if lower_name.ends_with(".db") || lower_name.ends_with(".ndjson") {
            return self.import_auto_ndjson_db(profile_id, trimmed, now_unix);
        }
        if lower_name.ends_with(".csv") {
            let first_line = trimmed.lines().next().unwrap_or("").to_ascii_lowercase();
            if first_line.contains("channel id") || first_line.contains("channel url") {
                return self.import_subscriptions(
                    profile_id,
                    ExchangeFormat::TakeoutCsv,
                    trimmed,
                    now_unix,
                );
            }
            let pl_title = playlist_title_from_filename(file_name);
            return self.import_takeout_playlist_csv(pl_title.as_deref(), trimmed, now_unix);
        }

        // JSON auto-detection (Takeout watch-history.json, search-history.json, subscriptions,
        // portable Ecclesia JSON, or NDJSON saved with a .json extension).
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(obj) = val.as_object() {
                if let Some(fmt) = obj.get("format").and_then(serde_json::Value::as_str) {
                    if fmt == "ecclesia-tube-subscriptions" {
                        return self.import_subscriptions(
                            profile_id,
                            ExchangeFormat::PortableJson,
                            trimmed,
                            now_unix,
                        );
                    }
                    if fmt == "ecclesia-tube-playlists" {
                        return self.import_playlists(
                            ExchangeFormat::PortableJson,
                            trimmed,
                            now_unix,
                        );
                    }
                    if fmt == "ecclesia-tube-history" {
                        return self.import_history(
                            ExchangeFormat::PortableJson,
                            trimmed,
                            now_unix,
                        );
                    }
                    if fmt == "ecclesia-tube-search-history" {
                        return self.import_search_history_json(trimmed, now_unix);
                    }
                }
                if obj.get("subscriptions").is_some() {
                    return self
                        .import_subscriptions(
                            profile_id,
                            ExchangeFormat::MobileSubscriptionsJson,
                            trimmed,
                            now_unix,
                        )
                        .or_else(|_| {
                            self.import_subscriptions(
                                profile_id,
                                ExchangeFormat::TakeoutJson,
                                trimmed,
                                now_unix,
                            )
                        });
                }
            }
            if let Some(arr) = val.as_array() {
                if let Some(first) = arr.first() {
                    let title = first
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let title_url = first
                        .get("titleUrl")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    if title.starts_with("Searched for ") || title_url.contains("search_query=") {
                        return self.import_search_history_json(trimmed, now_unix);
                    }
                    if first.get("titleUrl").is_some() || title.starts_with("Watched ") {
                        return self.import_history(ExchangeFormat::TakeoutJson, trimmed, now_unix);
                    }
                    if first.pointer("/snippet/resourceId/channelId").is_some()
                        || first.get("channel_id").is_some()
                    {
                        return self.import_subscriptions(
                            profile_id,
                            ExchangeFormat::TakeoutJson,
                            trimmed,
                            now_unix,
                        );
                    }
                }
                if lower_name.contains("search") {
                    return self.import_search_history_json(trimmed, now_unix);
                }
                if lower_name.contains("history") {
                    return self.import_history(ExchangeFormat::TakeoutJson, trimmed, now_unix);
                }
                return self.import_subscriptions(
                    profile_id,
                    ExchangeFormat::TakeoutJson,
                    trimmed,
                    now_unix,
                );
            }
        }

        // Fallback: NDJSON lines stored in a `.json` or `.txt` file.
        let ndjson_rep = self.import_auto_ndjson_db(profile_id, trimmed, now_unix)?;
        if ndjson_rep.subscriptions_imported > 0
            || ndjson_rep.playlists_imported > 0
            || ndjson_rep.history_imported > 0
        {
            return Ok(ndjson_rep);
        }
        Err(StoreError::ImportExport(
            "unrecognized YouTube export format; select a Google Takeout .zip, subscriptions.csv, playlist .csv, watch-history.json/.html, search-history.json, or .opml file".to_owned(),
        ))
    }

    fn import_youtube_takeout_zip(
        &self,
        profile_id: &ProfileId,
        archive_bytes: &[u8],
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
            .map_err(|err| StoreError::ImportExport(format!("invalid ZIP archive: {err}")))?;
        if archive.len() > MAX_EXTERNAL_ZIP_ENTRIES {
            return Err(StoreError::ImportExport(
                "Takeout ZIP contains more entries than the safe import limit".to_owned(),
            ));
        }

        let mut report = ImportReport::default();
        let mut total_read = 0u64;
        let mut matched_any = false;
        let mut watch_history_json_imported = false;
        let mut pending_watch_html: Option<String> = None;

        for idx in 0..archive.len() {
            let mut entry = archive
                .by_index(idx)
                .map_err(|err| StoreError::ImportExport(err.to_string()))?;
            let raw_name = entry
                .name()
                .map_err(|err| StoreError::ImportExport(err.to_string()))?
                .into_owned();
            let norm = raw_name.replace('\\', "/");
            if norm.ends_with('/') || norm.contains("..") || norm.starts_with('/') {
                continue;
            }
            let lower = norm.to_ascii_lowercase();
            let file_only = lower.rsplit('/').next().unwrap_or("");
            let is_relevant = file_only == "subscriptions.csv"
                || file_only == "subscriptions.json"
                || file_only == "subscriptions.opml"
                || file_only == "watch-history.json"
                || file_only == "watch-history.html"
                || file_only == "search-history.json"
                || (lower.contains("/playlists/") && file_only.ends_with(".csv"));
            if !is_relevant {
                continue;
            }
            // Skip Google Takeout's playlist metadata index file (`playlists.csv` with Playlist ID/Title
            // metadata rather than Video IDs) while importing every actual playlist videos CSV.
            if lower.contains("/playlists/") && file_only == "playlists.csv" {
                continue;
            }

            total_read = total_read.saturating_add(entry.size());
            if total_read > MAX_EXTERNAL_ZIP_TEXT_BYTES {
                return Err(StoreError::ImportExport(
                    "Takeout ZIP text entries exceed maximum safe import size".to_owned(),
                ));
            }
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_err() {
                report.skipped_records += 1;
                continue;
            }
            let trimmed = text.trim_start_matches('\u{feff}').trim();
            if trimmed.is_empty() {
                continue;
            }

            matched_any = true;
            if file_only == "subscriptions.csv" {
                merge_import_report(
                    &mut report,
                    self.import_subscriptions(
                        profile_id,
                        ExchangeFormat::TakeoutCsv,
                        trimmed,
                        now_unix,
                    )?,
                );
            } else if file_only == "subscriptions.json" {
                merge_import_report(
                    &mut report,
                    self.import_subscriptions(
                        profile_id,
                        ExchangeFormat::TakeoutJson,
                        trimmed,
                        now_unix,
                    )?,
                );
            } else if file_only == "subscriptions.opml" {
                merge_import_report(
                    &mut report,
                    self.import_subscriptions(profile_id, ExchangeFormat::Opml, trimmed, now_unix)?,
                );
            } else if file_only == "watch-history.json" {
                merge_import_report(
                    &mut report,
                    self.import_history(ExchangeFormat::TakeoutJson, trimmed, now_unix)?,
                );
                watch_history_json_imported = true;
            } else if file_only == "watch-history.html" {
                pending_watch_html = Some(trimmed.to_owned());
            } else if file_only == "search-history.json" {
                merge_import_report(
                    &mut report,
                    self.import_search_history_json(trimmed, now_unix)?,
                );
            } else if lower.contains("/playlists/") && file_only.ends_with(".csv") {
                let raw_leaf = norm.rsplit('/').next().unwrap_or(&norm);
                let pl_title = playlist_title_from_filename(raw_leaf);
                merge_import_report(
                    &mut report,
                    self.import_takeout_playlist_csv(pl_title.as_deref(), trimmed, now_unix)?,
                );
            }
        }

        if !watch_history_json_imported && let Some(html) = pending_watch_html {
            merge_import_report(
                &mut report,
                self.import_watch_history_html(&html, now_unix)?,
            );
        }

        if !matched_any {
            return Err(StoreError::ImportExport(
                "no YouTube Takeout data files (subscriptions.csv, playlists/*.csv, watch-history.json/.html, search-history.json) were found in this ZIP archive".to_owned(),
            ));
        }
        Ok(report)
    }

    /// Imports a FreeShow export (`.project` ZIP bundle, standalone `.project` JSON, `.show`,
    /// `.shows`, `.zip`, or `.json`) by extracting all embedded YouTube media items into
    /// persistent local playlists.
    ///
    /// # Errors
    /// Returns [`StoreError::ImportExport`] if the export cannot be parsed or contains no YouTube links.
    pub fn import_freeshow_export_bytes(
        &self,
        file_name: &str,
        bytes: &[u8],
        now_unix: i64,
    ) -> Result<ImportReport, StoreError> {
        let mut parsed_docs: Vec<(String, serde_json::Value)> = Vec::new();
        let is_zip = bytes.len() >= 4 && &bytes[..4] == b"PK\x03\x04";

        if is_zip {
            let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|err| {
                StoreError::ImportExport(format!("invalid FreeShow ZIP bundle: {err}"))
            })?;
            if archive.len() > MAX_EXTERNAL_ZIP_ENTRIES {
                return Err(StoreError::ImportExport(
                    "FreeShow archive contains too many entries".to_owned(),
                ));
            }
            let mut total_read = 0u64;
            for idx in 0..archive.len() {
                let mut entry = archive
                    .by_index(idx)
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?;
                let raw_name = entry
                    .name()
                    .map_err(|err| StoreError::ImportExport(err.to_string()))?
                    .into_owned();
                let norm = raw_name.replace('\\', "/");
                if norm.ends_with('/') || norm.contains("..") || norm.starts_with('/') {
                    continue;
                }
                let lower = norm.to_ascii_lowercase();
                if !(lower.ends_with(".json")
                    || lower.ends_with(".show")
                    || lower.ends_with(".shows")
                    || lower.ends_with(".project"))
                {
                    continue;
                }
                total_read = total_read.saturating_add(entry.size());
                if total_read > MAX_EXTERNAL_ZIP_TEXT_BYTES {
                    return Err(StoreError::ImportExport(
                        "FreeShow JSON entries exceed maximum safe import size".to_owned(),
                    ));
                }
                let mut text = String::new();
                if entry.read_to_string(&mut text).is_ok()
                    && let Ok(val) = serde_json::from_str::<serde_json::Value>(
                        text.trim_start_matches('\u{feff}').trim(),
                    )
                {
                    let label = norm.rsplit('/').next().unwrap_or(&norm).to_owned();
                    parsed_docs.push((label, val));
                }
            }
        } else {
            let text = std::str::from_utf8(bytes).map_err(|err| {
                StoreError::ImportExport(format!("FreeShow file is not valid UTF-8: {err}"))
            })?;
            let val: serde_json::Value = serde_json::from_str(
                text.trim_start_matches('\u{feff}').trim(),
            )
            .map_err(|err| StoreError::ImportExport(format!("invalid FreeShow JSON: {err}")))?;
            parsed_docs.push((file_name.to_owned(), val));
        }

        if parsed_docs.is_empty() {
            return Err(StoreError::ImportExport(
                "no readable FreeShow JSON data (.project / .show / data.json) found".to_owned(),
            ));
        }

        let mut report = ImportReport::default();
        let mut total_found = 0usize;
        let fallback_base =
            playlist_title_from_filename(file_name).unwrap_or_else(|| "FreeShow Import".to_owned());

        for (doc_name, doc) in parsed_docs {
            let mut items: Vec<(String, Option<String>)> = Vec::new();
            let mut seen: BTreeSet<String> = BTreeSet::new();
            collect_freeshow_youtube_items(&doc, &mut seen, &mut items);
            if items.is_empty() {
                continue;
            }
            total_found += items.len();

            let raw_title = doc
                .pointer("/project/name")
                .and_then(serde_json::Value::as_str)
                .or_else(|| doc.get("name").and_then(serde_json::Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    if doc_name.eq_ignore_ascii_case("data.json") {
                        Some(fallback_base.clone())
                    } else {
                        playlist_title_from_filename(&doc_name)
                    }
                })
                .unwrap_or_else(|| fallback_base.clone());
            let title = if raw_title.to_ascii_lowercase().starts_with("freeshow") {
                raw_title
            } else {
                format!("FreeShow: {raw_title}")
            };
            let pid = slugify_playlist_id("freeshow", &title)?;
            let first_thumb = items
                .first()
                .map(|(vid, _)| format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"));

            if self.get_playlist(&pid)?.is_none() {
                self.create_playlist(&PlaylistSummary {
                    id: pid.clone(),
                    title,
                    description: "Imported from FreeShow export.".to_owned(),
                    item_count: 0,
                    thumbnail_url: first_thumb,
                    is_local: true,
                    is_protected: false,
                    updated_at_unix: now_unix,
                })?;
                report.playlists_imported += 1;
            }

            let channel_id = fallback_channel_id()?;
            for (idx, (vid, label_opt)) in items.into_iter().enumerate() {
                let Ok(video_id) = VideoId::try_new(&vid) else {
                    report.skipped_records += 1;
                    continue;
                };
                let thumb = Some(format!(
                    "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                    video_id.as_str()
                ));
                let video_title = label_opt
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("YouTube Video {}", video_id.as_str()));
                let entry = PlaylistEntry {
                    entry_id: format!("freeshow-{}-{idx}-{}", pid.as_str(), video_id.as_str()),
                    video: VideoSummary {
                        id: video_id,
                        title: video_title,
                        channel_id: channel_id.clone(),
                        channel_name: "FreeShow Media".to_owned(),
                        duration_secs: None,
                        view_count: None,
                        published_unix: None,
                        thumbnail_url: thumb,
                        kind: FeedKind::Videos,
                        is_live: false,
                        is_upcoming: false,
                    },
                    position: idx,
                    added_at_unix: now_unix,
                };
                if self.add_playlist_item(&pid, &entry, DuplicatePolicy::SkipIfPresent)? {
                    report.playlist_items_imported += 1;
                }
            }
        }

        if total_found == 0 {
            return Err(StoreError::ImportExport(
                "no YouTube video links or IDs were found inside this FreeShow export".to_owned(),
            ));
        }

        Ok(report)
    }

    fn export_subscriptions_opml(
        &self,
        profile_id: &ProfileId,
        subs: &[Subscription],
    ) -> Result<String, StoreError> {
        let tree = self.list_folder_tree(profile_id)?;
        let mut by_folder: BTreeMap<FolderId, Vec<&Subscription>> = BTreeMap::new();
        let mut unfiled = Vec::new();

        for sub in subs {
            let fids = self.list_channel_folders(profile_id, &sub.channel_id)?;
            if fids.is_empty() {
                unfiled.push(sub);
            } else {
                for fid in fids {
                    by_folder.entry(fid).or_default().push(sub);
                }
            }
        }

        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  <head>\n    <title>Ecclesia Tube Subscriptions</title>\n  </head>\n  <body>\n",
        );
        for node in &tree {
            write_opml_folder(&mut xml, node, &by_folder, 4);
        }
        for sub in unfiled {
            write_opml_channel(&mut xml, sub, 4);
        }
        xml.push_str("  </body>\n</opml>\n");
        Ok(xml)
    }

    fn import_subscriptions_opml(
        &self,
        profile_id: &ProfileId,
        xml: &str,
        now_unix: i64,
        report: &mut ImportReport,
    ) -> Result<(), StoreError> {
        let mut reader = Reader::from_str(xml);
        let mut outline_stack: Vec<Option<FolderId>> = Vec::new();
        let mut folder_counter = 0usize;

        loop {
            match reader.read_event() {
                Ok(Event::Start(ref e)) if e.name().as_ref().eq_ignore_ascii_case("outline") => {
                    let attrs = read_xml_attrs(e)?;
                    let current_folder = outline_stack.iter().rev().find_map(Option::as_ref);
                    if let Some(xml_url) = attrs.get("xmlurl") {
                        self.import_opml_channel(
                            profile_id,
                            xml_url,
                            attrs.get("text").or_else(|| attrs.get("title")),
                            current_folder,
                            now_unix,
                            report,
                        )?;
                        outline_stack.push(None);
                    } else if let Some(name) = attrs.get("text").or_else(|| attrs.get("title")) {
                        folder_counter += 1;
                        let fid = FolderId::try_new(format!("opml-folder-{folder_counter}"))?;
                        let parent_id = current_folder.cloned();
                        let _ = self.create_folder(&SubscriptionFolder {
                            id: fid.clone(),
                            profile_id: profile_id.clone(),
                            parent_id,
                            name: name.clone(),
                            sort_order: i32::try_from(folder_counter).unwrap_or(0),
                        });
                        report.folders_imported += 1;
                        outline_stack.push(Some(fid));
                    } else {
                        outline_stack.push(None);
                    }
                }
                Ok(Event::Empty(ref e)) if e.name().as_ref().eq_ignore_ascii_case("outline") => {
                    let attrs = read_xml_attrs(e)?;
                    let current_folder = outline_stack.iter().rev().find_map(Option::as_ref);
                    if let Some(xml_url) = attrs.get("xmlurl") {
                        self.import_opml_channel(
                            profile_id,
                            xml_url,
                            attrs.get("text").or_else(|| attrs.get("title")),
                            current_folder,
                            now_unix,
                            report,
                        )?;
                    }
                }
                Ok(Event::End(ref e)) if e.name().as_ref().eq_ignore_ascii_case("outline") => {
                    outline_stack.pop();
                }
                Ok(Event::Eof) => break,
                Err(err) => return Err(StoreError::ImportExport(err.to_string())),
                _ => {}
            }
        }
        Ok(())
    }

    fn import_opml_channel(
        &self,
        profile_id: &ProfileId,
        xml_url: &str,
        title: Option<&String>,
        folder_id: Option<&FolderId>,
        now_unix: i64,
        report: &mut ImportReport,
    ) -> Result<(), StoreError> {
        let Some(raw_cid) = extract_channel_id_from_url(xml_url) else {
            report.skipped_records += 1;
            return Ok(());
        };
        let Ok(channel_id) = ChannelId::try_new(&raw_cid) else {
            report.skipped_records += 1;
            return Ok(());
        };
        let channel_name = title
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(channel_id.as_str())
            .to_owned();
        self.upsert_subscription(
            profile_id,
            &Subscription {
                channel_id: channel_id.clone(),
                channel_name,
                avatar_url: None,
                subscriber_count: None,
                folder_id: folder_id.cloned(),
                rss_etag: None,
                subscribed_at_unix: now_unix,
            },
        )?;
        if let Some(fid) = folder_id {
            let _ = self.assign_channel_to_folder(profile_id, &channel_id, fid);
        }
        report.subscriptions_imported += 1;
        Ok(())
    }
}

fn read_xml_attrs(
    e: &quick_xml::events::BytesStart<'_>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let mut map = BTreeMap::new();
    for attr_res in e.attributes() {
        let attr = attr_res.map_err(|err| StoreError::ImportExport(err.to_string()))?;
        let key = attr.key.as_ref().to_ascii_lowercase();
        let val = attr
            .normalized_value(quick_xml::XmlVersion::default())
            .map_err(|err| StoreError::ImportExport(err.to_string()))?;
        map.insert(key, val.into_owned());
    }
    Ok(map)
}

fn write_opml_folder(
    xml: &mut String,
    node: &crate::models::FolderTreeNode,
    by_folder: &BTreeMap<FolderId, Vec<&Subscription>>,
    indent: usize,
) {
    let pad = " ".repeat(indent);
    let escaped_name = xml_escape(&node.folder.name);
    let _ = writeln!(
        xml,
        "{pad}<outline text=\"{escaped_name}\" title=\"{escaped_name}\">"
    );
    for child in &node.children {
        write_opml_folder(xml, child, by_folder, indent + 2);
    }
    if let Some(subs) = by_folder.get(&node.folder.id) {
        for sub in subs {
            write_opml_channel(xml, sub, indent + 2);
        }
    }
    let _ = writeln!(xml, "{pad}</outline>");
}

fn write_opml_channel(xml: &mut String, sub: &Subscription, indent: usize) {
    let pad = " ".repeat(indent);
    let name = xml_escape(&sub.channel_name);
    let url = format!(
        "https://www.youtube.com/feeds/videos.xml?channel_id={}",
        xml_escape(sub.channel_id.as_str())
    );
    let _ = writeln!(
        xml,
        "{pad}<outline text=\"{name}\" title=\"{name}\" type=\"rss\" xmlUrl=\"{url}\" />"
    );
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let doubled = field.replace('"', "\"\"");
        format!("\"{doubled}\"")
    } else {
        field.to_owned()
    }
}

fn parse_csv(input: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    if !(row.len() == 1 && row[0].is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                '\r' => {}
                other => field.push(other),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn extract_channel_id_from_url(url: &str) -> Option<String> {
    if let Some((_, tail)) = url.split_once("channel_id=") {
        let token = tail.split(['&', '#', ' ']).next().unwrap_or("").trim();
        if !token.is_empty() {
            return Some(token.to_owned());
        }
    }
    if let Some((_, tail)) = url.split_once("/channel/") {
        let token = tail.split(['/', '?', '#', ' ']).next().unwrap_or("").trim();
        if !token.is_empty() {
            return Some(token.to_owned());
        }
    }
    None
}

fn extract_video_id_from_url(url: &str) -> Option<String> {
    if let Some((_, tail)) = url.split_once("v=") {
        let token = tail
            .split(['&', '#', ' ', '"', '\'', '<', '>'])
            .next()
            .unwrap_or("")
            .trim();
        if !token.is_empty() {
            return Some(token.to_owned());
        }
    }
    for marker in ["youtu.be/", "/shorts/", "/embed/", "/live/"] {
        if let Some((_, tail)) = url.split_once(marker) {
            let token = tail
                .split(['/', '?', '&', '#', ' ', '"', '\'', '<', '>'])
                .next()
                .unwrap_or("")
                .trim();
            if !token.is_empty() {
                return Some(token.to_owned());
            }
        }
    }
    None
}

fn merge_import_report(dst: &mut ImportReport, src: ImportReport) {
    dst.profiles_imported += src.profiles_imported;
    dst.folders_imported += src.folders_imported;
    dst.subscriptions_imported += src.subscriptions_imported;
    dst.overrides_imported += src.overrides_imported;
    dst.playlists_imported += src.playlists_imported;
    dst.playlist_items_imported += src.playlist_items_imported;
    dst.history_imported += src.history_imported;
    dst.search_history_imported += src.search_history_imported;
    dst.study_notes_imported += src.study_notes_imported;
    dst.saved_searches_imported += src.saved_searches_imported;
    dst.settings_imported = dst.settings_imported || src.settings_imported;
    dst.skipped_records += src.skipped_records;
}

fn playlist_title_from_filename(file_name: &str) -> Option<String> {
    let leaf = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim();
    let stem = leaf
        .rsplit_once('.')
        .map_or(leaf, |(before, _)| before)
        .trim();
    let cleaned = stem
        .strip_suffix("-videos")
        .or_else(|| stem.strip_suffix("_videos"))
        .unwrap_or(stem)
        .trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_owned())
    }
}

fn slugify_playlist_id(prefix: &str, raw_title: &str) -> Result<PlaylistId, StoreError> {
    let mut slug = String::with_capacity(prefix.len() + raw_title.len() + 2);
    slug.push_str(prefix);
    slug.push('-');
    let mut prev_dash = true;
    for ch in raw_title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 80 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug == prefix {
        slug.push_str("-imported");
    }
    Ok(PlaylistId::try_new(slug)?)
}

/// Parses an ISO-8601 UTC/offset timestamp (such as `"2024-03-25T20:42:08+00:00"` or
/// `"2026-07-24T12:34:56.000Z"`) into Unix epoch seconds without external date crates.
fn parse_iso8601_unix(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.len() < 19 {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year: i64 = trimmed[0..4].parse().ok()?;
    let month: i64 = trimmed[5..7].parse().ok()?;
    let day: i64 = trimmed[8..10].parse().ok()?;
    let hour: i64 = trimmed[11..13].parse().ok()?;
    let min: i64 = trimmed[14..16].parse().ok()?;
    let sec: i64 = trimmed[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Howard Hinnant civil date to days since 1970-01-01.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut unix = days * 86_400 + hour * 3_600 + min * 60 + sec;

    // Optional fractional seconds and timezone offset (`Z`, `+HH:MM`, `-HH:MM`).
    let mut tz = &trimmed[19..];
    if let Some(after_dot) = tz.strip_prefix('.') {
        let non_digit = after_dot
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_dot.len());
        tz = &after_dot[non_digit..];
    }
    if let Some(sign_rest) = tz.strip_prefix('+').or_else(|| tz.strip_prefix('-')) {
        let sign: i64 = if tz.starts_with('+') { 1 } else { -1 };
        let clean: String = sign_rest.chars().filter(|c| *c != ':').collect();
        if clean.len() >= 4
            && let (Ok(oh), Ok(om)) = (clean[0..2].parse::<i64>(), clean[2..4].parse::<i64>())
        {
            unix -= sign * (oh * 3_600 + om * 60);
        }
    }
    Some(unix)
}

fn decode_basic_html_entities(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn is_plausible_youtube_video_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() == 11
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn collect_freeshow_youtube_items(
    node: &serde_json::Value,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<(String, Option<String>)>,
) {
    match node {
        serde_json::Value::Object(map) => {
            let item_type = map
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let label = map
                .get("name")
                .or_else(|| map.get("title"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with("http"))
                .map(str::to_owned);

            // FreeShow explicit YouTube media nodes (`{"type": "youtube", "id": "<videoId or URL>", "name": "..."}`).
            if item_type == "youtube" {
                for key in ["id", "src", "url", "path", "videoId"] {
                    if let Some(raw) = map.get(key).and_then(serde_json::Value::as_str) {
                        let vid = extract_video_id_from_url(raw).or_else(|| {
                            is_plausible_youtube_video_id(raw).then(|| raw.trim().to_owned())
                        });
                        if let Some(v) = vid
                            && seen.insert(v.clone())
                        {
                            out.push((v, label.clone()));
                        }
                    }
                }
            }

            // Any string field containing a YouTube watch / short / embed / live URL.
            for val in map.values() {
                if let Some(s) = val.as_str()
                    && (s.contains("youtube.com") || s.contains("youtu.be/"))
                    && let Some(vid) = extract_video_id_from_url(s)
                    && seen.insert(vid.clone())
                {
                    out.push((vid, label.clone()));
                }
            }

            for val in map.values() {
                collect_freeshow_youtube_items(val, seen, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_freeshow_youtube_items(item, seen, out);
            }
        }
        serde_json::Value::String(s) => {
            if (s.contains("youtube.com") || s.contains("youtu.be/"))
                && let Some(vid) = extract_video_id_from_url(s)
                && seen.insert(vid.clone())
            {
                out.push((vid, None));
            }
        }
        _ => {}
    }
}

fn write_zip_json<W: Write + std::io::Seek, T: Serialize>(
    writer: &mut ZipWriter<W>,
    name: &str,
    value: &T,
    opts: SimpleFileOptions,
) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|err| StoreError::ImportExport(err.to_string()))?;
    writer
        .start_file(name, opts)
        .map_err(|err| StoreError::ImportExport(err.to_string()))?;
    writer
        .write_all(&bytes)
        .map_err(|err| StoreError::Io(err.to_string()))?;
    Ok(())
}

fn parse_backup_json<T: for<'de> Deserialize<'de>>(
    files: &BTreeMap<String, Vec<u8>>,
    name: &str,
) -> Result<T, StoreError> {
    let bytes = files
        .get(name)
        .ok_or_else(|| StoreError::ImportExport(format!("missing `{name}` in backup archive")))?;
    serde_json::from_slice(bytes).map_err(|err| StoreError::ImportExport(err.to_string()))
}

fn fallback_channel_id() -> Result<ChannelId, StoreError> {
    Ok(ChannelId::try_new("UC_unknown_channel")?)
}
