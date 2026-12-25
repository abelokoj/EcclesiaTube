//! Local Media Workspace SQLite persistence (indexed folders & video/music/audio items) and
//! 100% local Year in Review (Visual Recap) analytics engine.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ecclesia_tube_core::{
    LocalMediaFolder, LocalMediaItem, LocalMediaKind, PlaybackSessionEvent, PlaybackSourceKind,
    RecapChannelRank, RecapFormatSplit, RecapPeriod, RecapVideoRank, YearRecapSummary,
    compute_listener_persona,
};
use rusqlite::{OptionalExtension, params};

use crate::{Store, StoreError};

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const TOPIC_STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "from", "this", "that", "into", "your", "about", "what", "when",
    "where", "which", "have", "will", "been", "were", "they", "them", "their", "there", "here",
    "how", "why", "who", "you", "our", "out", "all", "are", "was", "not", "but", "can", "his",
    "her", "she", "him", "its", "one", "two", "new", "day", "part", "full", "live", "official",
    "video", "audio", "music", "episode", "feat", "ft", "hd", "4k", "1080p", "2024", "2025",
    "2026", "2027",
];

impl Store {
    // ---------------------------------------------------------------------
    // Local Media Workspace: Watched Folders & Indexed Files
    // ---------------------------------------------------------------------

    /// Registers or updates a local media folder for the Local Media workspace.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn add_local_media_folder(&self, folder: &LocalMediaFolder) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO local_media_folders (path, label, media_filter, added_at_unix, last_scanned_unix)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET
                 label = excluded.label,
                 media_filter = excluded.media_filter,
                 last_scanned_unix = COALESCE(excluded.last_scanned_unix, local_media_folders.last_scanned_unix)",
            params![
                folder.path,
                folder.label,
                folder.media_filter,
                folder.added_at_unix,
                folder.last_scanned_unix,
            ],
        )?;
        Ok(())
    }

    /// Removes a local media folder and optionally deletes items indexed solely from that folder.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn remove_local_media_folder(
        &self,
        folder_path: &str,
        remove_indexed_items: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM local_media_folders WHERE path = ?1",
            params![folder_path],
        )?;
        if remove_indexed_items {
            self.conn.execute(
                "DELETE FROM local_media_items WHERE folder_path = ?1",
                params![folder_path],
            )?;
        }
        Ok(())
    }

    /// Lists all configured local media library folders ordered by label.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn list_local_media_folders(&self) -> Result<Vec<LocalMediaFolder>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT path, label, media_filter, added_at_unix, last_scanned_unix
             FROM local_media_folders
             ORDER BY label COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(LocalMediaFolder {
                path: row.get(0)?,
                label: row.get(1)?,
                media_filter: row.get(2)?,
                added_at_unix: row.get(3)?,
                last_scanned_unix: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Updates `last_scanned_unix` for an indexed local media folder.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn mark_local_folder_scanned(
        &self,
        folder_path: &str,
        scanned_unix: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE local_media_folders SET last_scanned_unix = ?1 WHERE path = ?2",
            params![scanned_unix, folder_path],
        )?;
        Ok(())
    }

    /// Upserts a single local media item while preserving existing resume position, play count,
    /// favorite state, and known duration if already recorded.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn upsert_local_media_item(&self, item: &LocalMediaItem) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO local_media_items (
                id, path, title, artist, album, media_kind, extension,
                file_size_bytes, duration_secs, modified_unix, resume_secs,
                play_count, last_played_unix, folder_path, is_favorite
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(path) DO UPDATE SET
                title = excluded.title,
                artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE local_media_items.artist END,
                album = CASE WHEN excluded.album != '' THEN excluded.album ELSE local_media_items.album END,
                media_kind = excluded.media_kind,
                extension = excluded.extension,
                file_size_bytes = excluded.file_size_bytes,
                duration_secs = COALESCE(excluded.duration_secs, local_media_items.duration_secs),
                modified_unix = excluded.modified_unix,
                folder_path = CASE WHEN excluded.folder_path != '' THEN excluded.folder_path ELSE local_media_items.folder_path END",
            params![
                item.id,
                item.path,
                item.title,
                item.artist,
                item.album,
                item.media_kind.as_str(),
                item.extension,
                i64::try_from(item.file_size_bytes).unwrap_or(i64::MAX),
                item.duration_secs
                    .map(|d| i64::try_from(d).unwrap_or(i64::MAX)),
                item.modified_unix,
                i64::try_from(item.resume_secs).unwrap_or(i64::MAX),
                i64::try_from(item.play_count).unwrap_or(i64::MAX),
                item.last_played_unix,
                item.folder_path,
                i64::from(item.is_favorite),
            ],
        )?;
        Ok(())
    }

    /// Batch-upserts scanned local media items inside a single SQLite transaction.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite transaction or write failure.
    pub fn upsert_local_media_items(&self, items: &[LocalMediaItem]) -> Result<usize, StoreError> {
        if items.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO local_media_items (
                    id, path, title, artist, album, media_kind, extension,
                    file_size_bytes, duration_secs, modified_unix, resume_secs,
                    play_count, last_played_unix, folder_path, is_favorite
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(path) DO UPDATE SET
                    title = excluded.title,
                    artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE local_media_items.artist END,
                    album = CASE WHEN excluded.album != '' THEN excluded.album ELSE local_media_items.album END,
                    media_kind = excluded.media_kind,
                    extension = excluded.extension,
                    file_size_bytes = excluded.file_size_bytes,
                    duration_secs = COALESCE(excluded.duration_secs, local_media_items.duration_secs),
                    modified_unix = excluded.modified_unix,
                    folder_path = CASE WHEN excluded.folder_path != '' THEN excluded.folder_path ELSE local_media_items.folder_path END",
            )?;
            for item in items {
                stmt.execute(params![
                    item.id,
                    item.path,
                    item.title,
                    item.artist,
                    item.album,
                    item.media_kind.as_str(),
                    item.extension,
                    i64::try_from(item.file_size_bytes).unwrap_or(i64::MAX),
                    item.duration_secs
                        .map(|d| i64::try_from(d).unwrap_or(i64::MAX)),
                    item.modified_unix,
                    i64::try_from(item.resume_secs).unwrap_or(i64::MAX),
                    i64::try_from(item.play_count).unwrap_or(i64::MAX),
                    item.last_played_unix,
                    item.folder_path,
                    i64::from(item.is_favorite),
                ])?;
            }
        }
        tx.commit()?;
        Ok(items.len())
    }

    /// Lists indexed local media items, optionally filtered by [`LocalMediaKind`].
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn list_local_media_items(
        &self,
        kind_filter: Option<LocalMediaKind>,
    ) -> Result<Vec<LocalMediaItem>, StoreError> {
        let mut out = Vec::new();
        if let Some(kind) = kind_filter {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, path, title, artist, album, media_kind, extension,
                        file_size_bytes, duration_secs, modified_unix, resume_secs,
                        play_count, last_played_unix, folder_path, is_favorite
                 FROM local_media_items
                 WHERE media_kind = ?1
                 ORDER BY COALESCE(last_played_unix, 0) DESC, title COLLATE NOCASE ASC",
            )?;
            let rows = stmt.query_map(params![kind.as_str()], map_local_media_row)?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, path, title, artist, album, media_kind, extension,
                        file_size_bytes, duration_secs, modified_unix, resume_secs,
                        play_count, last_played_unix, folder_path, is_favorite
                 FROM local_media_items
                 ORDER BY COALESCE(last_played_unix, 0) DESC, title COLLATE NOCASE ASC",
            )?;
            let rows = stmt.query_map([], map_local_media_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Fetches a single local media item by its deterministic ID.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn get_local_media_item(&self, id: &str) -> Result<Option<LocalMediaItem>, StoreError> {
        self.conn
            .query_row(
                "SELECT id, path, title, artist, album, media_kind, extension,
                        file_size_bytes, duration_secs, modified_unix, resume_secs,
                        play_count, last_played_unix, folder_path, is_favorite
                 FROM local_media_items WHERE id = ?1",
                params![id],
                map_local_media_row,
            )
            .optional()
            .map_err(StoreError::from)
    }

    /// Updates saved resume position, optional discovered duration, play count, and timestamp for
    /// a local media item.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn update_local_media_progress(
        &self,
        item_id: &str,
        resume_secs: u64,
        duration_secs: Option<u64>,
        increment_play_count: bool,
        played_at_unix: i64,
    ) -> Result<(), StoreError> {
        let delta: i64 = if increment_play_count { 1 } else { 0 };
        self.conn.execute(
            "UPDATE local_media_items
             SET resume_secs = ?1,
                 duration_secs = COALESCE(?2, duration_secs),
                 play_count = play_count + ?3,
                 last_played_unix = ?4
             WHERE id = ?5",
            params![
                i64::try_from(resume_secs).unwrap_or(i64::MAX),
                duration_secs.map(|d| i64::try_from(d).unwrap_or(i64::MAX)),
                delta,
                played_at_unix,
                item_id,
            ],
        )?;
        Ok(())
    }

    /// Toggles the starred/favorite flag on a local media item and returns the new state.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn toggle_local_media_favorite(&self, item_id: &str) -> Result<bool, StoreError> {
        let current: i64 = self
            .conn
            .query_row(
                "SELECT is_favorite FROM local_media_items WHERE id = ?1",
                params![item_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let next = current == 0;
        self.conn.execute(
            "UPDATE local_media_items SET is_favorite = ?1 WHERE id = ?2",
            params![i64::from(next), item_id],
        )?;
        Ok(next)
    }

    /// Removes a local media item entry from the SQLite index (never deletes the file on disk).
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn delete_local_media_item(&self, item_id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM local_media_items WHERE id = ?1",
            params![item_id],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Playback Sessions & Visual Year in Review (Recap) Analytics
    // ---------------------------------------------------------------------

    /// Persists a playback session event used to power high-fidelity Year in Review analytics.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn record_playback_session(&self, event: &PlaybackSessionEvent) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO playback_sessions (
                id, media_id, title, creator_id, creator_name, thumbnail_url,
                local_path, source_kind, watched_secs, played_at_unix
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                watched_secs = MAX(playback_sessions.watched_secs, excluded.watched_secs),
                played_at_unix = excluded.played_at_unix",
            params![
                event.id,
                event.media_id,
                event.title,
                event.creator_id,
                event.creator_name,
                event.thumbnail_url,
                event.local_path,
                event.source_kind.as_str(),
                i64::try_from(event.watched_secs).unwrap_or(i64::MAX),
                event.played_at_unix,
            ],
        )?;
        Ok(())
    }

    /// Returns all calendar years (descending) that have recorded playback in local SQLite.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn available_recap_years(&self) -> Result<Vec<i32>, StoreError> {
        let mut years = BTreeSet::new();
        for sql in [
            "SELECT watched_at_unix FROM history WHERE watched_at_unix > 0",
            "SELECT last_played_unix FROM local_media_items WHERE last_played_unix IS NOT NULL AND last_played_unix > 0",
            "SELECT played_at_unix FROM playback_sessions WHERE played_at_unix > 0",
        ] {
            let mut stmt = self.conn.prepare_cached(sql)?;
            let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
            for row in rows {
                let ts = row?;
                let (year, _, _, _) = utc_date_hour_from_unix(ts);
                if (2000..=2100).contains(&year) {
                    years.insert(year);
                }
            }
        }
        Ok(years.into_iter().rev().collect())
    }

    /// Computes a complete 100% local [`YearRecapSummary`] for `period`, merging explicit
    /// `playback_sessions`, `history`, `local_media_items`, and cached channel avatars from
    /// `subscriptions`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn compute_year_recap(
        &self,
        period: RecapPeriod,
        now_unix: i64,
    ) -> Result<YearRecapSummary, StoreError> {
        let mut records: Vec<RecapEventRecord> = Vec::new();
        let mut session_media_seen: BTreeSet<String> = BTreeSet::new();

        // 1. Load explicit playback sessions (supports multiple replays of the same video/track).
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT media_id, title, creator_id, creator_name, thumbnail_url,
                        local_path, source_kind, watched_secs, played_at_unix
                 FROM playback_sessions",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(RecapEventRecord {
                    media_id: r.get(0)?,
                    title: r.get(1)?,
                    creator_id: r.get(2)?,
                    creator_name: r.get(3)?,
                    thumbnail_url: r.get(4)?,
                    local_path: r.get(5)?,
                    source_kind: PlaybackSourceKind::from_db_str(&r.get::<_, String>(6)?),
                    watched_secs: u64::try_from(r.get::<_, i64>(7)?.max(0)).unwrap_or(0),
                    played_at_unix: r.get(8)?,
                    play_count: 1,
                })
            })?;
            for row in rows {
                let rec = row?;
                if matches_recap_period(rec.played_at_unix, period, now_unix) {
                    session_media_seen.insert(rec.media_id.clone());
                    records.push(rec);
                }
            }
        }

        // 2. Backfill from existing Watch History entries not yet represented by explicit sessions.
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT video_id, title, channel_id, channel_name, duration_secs,
                        thumbnail_url, progress_secs, watched_at_unix, feed_kind, is_live
                 FROM history",
            )?;
            let rows = stmt.query_map([], |r| {
                let video_id: String = r.get(0)?;
                let title: String = r.get(1)?;
                let channel_id: String = r.get(2)?;
                let channel_name: String = r.get(3)?;
                let duration_secs: Option<i64> = r.get(4)?;
                let thumbnail_url: Option<String> = r.get(5)?;
                let progress_secs: i64 = r.get(6)?;
                let watched_at_unix: i64 = r.get(7)?;
                let feed_kind: String = r.get(8)?;
                let is_live: i64 = r.get(9)?;
                let effective_secs = if progress_secs > 0 {
                    progress_secs
                } else {
                    duration_secs.unwrap_or(60).min(3600)
                };
                let source_kind = if is_live != 0 || feed_kind == "live" {
                    PlaybackSourceKind::OnlineLive
                } else if feed_kind == "shorts" {
                    PlaybackSourceKind::OnlineShort
                } else {
                    PlaybackSourceKind::OnlineVideo
                };
                Ok(RecapEventRecord {
                    media_id: video_id,
                    title,
                    creator_id: channel_id,
                    creator_name: channel_name,
                    thumbnail_url,
                    local_path: None,
                    source_kind,
                    watched_secs: u64::try_from(effective_secs.max(0)).unwrap_or(0),
                    played_at_unix: watched_at_unix,
                    play_count: 1,
                })
            })?;
            for row in rows {
                let rec = row?;
                if !session_media_seen.contains(&rec.media_id)
                    && matches_recap_period(rec.played_at_unix, period, now_unix)
                {
                    records.push(rec);
                }
            }
        }

        // 3. Backfill from played Local Media Library items not already in explicit sessions.
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, path, title, artist, album, media_kind, duration_secs,
                        resume_secs, play_count, last_played_unix
                 FROM local_media_items
                 WHERE last_played_unix IS NOT NULL AND (play_count > 0 OR resume_secs > 0)",
            )?;
            let rows = stmt.query_map([], |r| {
                let id: String = r.get(0)?;
                let path: String = r.get(1)?;
                let title: String = r.get(2)?;
                let artist: String = r.get(3)?;
                let album: String = r.get(4)?;
                let kind = LocalMediaKind::from_db_str(&r.get::<_, String>(5)?);
                let duration_secs: Option<i64> = r.get(6)?;
                let resume_secs: i64 = r.get(7)?;
                let play_count: i64 = r.get(8)?;
                let last_played_unix: i64 = r.get(9)?;
                let creator_name = if !artist.trim().is_empty() {
                    artist
                } else if !album.trim().is_empty() {
                    album
                } else {
                    "Local Library".to_owned()
                };
                let per_play = if resume_secs > 0 {
                    resume_secs
                } else {
                    duration_secs.unwrap_or(180).min(7200)
                };
                let count = usize::try_from(play_count.max(1)).unwrap_or(1);
                let total_secs = u64::try_from(per_play.max(0))
                    .unwrap_or(0)
                    .saturating_mul(count as u64);
                let source_kind = match kind {
                    LocalMediaKind::Music => PlaybackSourceKind::LocalMusic,
                    LocalMediaKind::Audio => PlaybackSourceKind::LocalAudio,
                    LocalMediaKind::Video | LocalMediaKind::Playlist => {
                        PlaybackSourceKind::LocalVideo
                    }
                };
                Ok(RecapEventRecord {
                    media_id: id,
                    title,
                    creator_id: format!("local:{}", creator_name.to_ascii_lowercase()),
                    creator_name,
                    thumbnail_url: None,
                    local_path: Some(path),
                    source_kind,
                    watched_secs: total_secs,
                    played_at_unix: last_played_unix,
                    play_count: count,
                })
            })?;
            for row in rows {
                let rec = row?;
                if !session_media_seen.contains(&rec.media_id)
                    && matches_recap_period(rec.played_at_unix, period, now_unix)
                {
                    records.push(rec);
                }
            }
        }

        // Load cached avatars from subscriptions so Top Channels show real channel portraits.
        let mut channel_avatars: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT channel_id, avatar_url FROM subscriptions WHERE avatar_url IS NOT NULL",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (cid, url) = row?;
                if !url.trim().is_empty() {
                    channel_avatars.entry(cid).or_insert(url);
                }
            }
        }

        Ok(aggregate_recap_records(period, &records, &channel_avatars))
    }
}

struct RecapEventRecord {
    media_id: String,
    title: String,
    creator_id: String,
    creator_name: String,
    thumbnail_url: Option<String>,
    local_path: Option<String>,
    source_kind: PlaybackSourceKind,
    watched_secs: u64,
    played_at_unix: i64,
    play_count: usize,
}

fn aggregate_recap_records(
    period: RecapPeriod,
    records: &[RecapEventRecord],
    channel_avatars: &HashMap<String, String>,
) -> YearRecapSummary {
    let mut summary = YearRecapSummary {
        period,
        period_label: period.display_label(),
        ..YearRecapSummary::default()
    };
    if records.is_empty() {
        return summary;
    }

    let mut online_video_ids: BTreeSet<String> = BTreeSet::new();
    let mut active_days: BTreeSet<i64> = BTreeSet::new();
    let mut monthly_secs = [0_u64; 12];
    let mut hourly = [0_u32; 24];
    let mut format_split = RecapFormatSplit::default();
    let mut channel_acc: BTreeMap<String, (String, usize, u64)> = BTreeMap::new();
    let mut video_acc: BTreeMap<String, RecapVideoRank> = BTreeMap::new();
    let mut keyword_counts: HashMap<String, usize> = HashMap::new();

    for rec in records {
        summary.total_watch_secs = summary.total_watch_secs.saturating_add(rec.watched_secs);
        match rec.source_kind {
            PlaybackSourceKind::OnlineVideo => {
                online_video_ids.insert(rec.media_id.clone());
                format_split.online_video_secs = format_split
                    .online_video_secs
                    .saturating_add(rec.watched_secs);
            }
            PlaybackSourceKind::OnlineShort => {
                online_video_ids.insert(rec.media_id.clone());
                format_split.online_short_secs = format_split
                    .online_short_secs
                    .saturating_add(rec.watched_secs);
            }
            PlaybackSourceKind::OnlineLive => {
                online_video_ids.insert(rec.media_id.clone());
                format_split.online_live_secs = format_split
                    .online_live_secs
                    .saturating_add(rec.watched_secs);
            }
            PlaybackSourceKind::LocalVideo => {
                summary.total_local_media_plays = summary
                    .total_local_media_plays
                    .saturating_add(rec.play_count);
                summary.total_local_media_secs = summary
                    .total_local_media_secs
                    .saturating_add(rec.watched_secs);
                format_split.local_video_secs = format_split
                    .local_video_secs
                    .saturating_add(rec.watched_secs);
            }
            PlaybackSourceKind::LocalMusic => {
                summary.total_local_media_plays = summary
                    .total_local_media_plays
                    .saturating_add(rec.play_count);
                summary.total_local_media_secs = summary
                    .total_local_media_secs
                    .saturating_add(rec.watched_secs);
                format_split.local_music_secs = format_split
                    .local_music_secs
                    .saturating_add(rec.watched_secs);
            }
            PlaybackSourceKind::LocalAudio => {
                summary.total_local_media_plays = summary
                    .total_local_media_plays
                    .saturating_add(rec.play_count);
                summary.total_local_media_secs = summary
                    .total_local_media_secs
                    .saturating_add(rec.watched_secs);
                format_split.local_audio_secs = format_split
                    .local_audio_secs
                    .saturating_add(rec.watched_secs);
            }
        }

        if rec.played_at_unix > 0 {
            let day_index = rec.played_at_unix.div_euclid(86_400);
            active_days.insert(day_index);
            let (_, month, _, hour) = utc_date_hour_from_unix(rec.played_at_unix);
            if let Some(slot) = monthly_secs.get_mut(month) {
                *slot = slot.saturating_add(rec.watched_secs);
            }
            if let Some(hslot) = hourly.get_mut(usize::from(hour)) {
                *hslot = hslot.saturating_add(u32::try_from(rec.play_count).unwrap_or(1));
            }
        }

        let creator_key = if rec.creator_id.trim().is_empty() {
            rec.creator_name.to_ascii_lowercase()
        } else {
            rec.creator_id.clone()
        };
        let creator_label = if rec.creator_name.trim().is_empty() {
            "Unknown Creator".to_owned()
        } else {
            rec.creator_name.clone()
        };
        let entry = channel_acc
            .entry(creator_key)
            .or_insert_with(|| (creator_label, 0, 0));
        entry.1 = entry.1.saturating_add(rec.play_count);
        entry.2 = entry.2.saturating_add(rec.watched_secs);

        let v_entry = video_acc
            .entry(rec.media_id.clone())
            .or_insert_with(|| RecapVideoRank {
                media_id: rec.media_id.clone(),
                title: rec.title.clone(),
                creator_name: rec.creator_name.clone(),
                thumbnail_url: rec.thumbnail_url.clone(),
                local_path: rec.local_path.clone(),
                source_kind: rec.source_kind,
                play_count: 0,
                total_secs: 0,
            });
        v_entry.play_count = v_entry.play_count.saturating_add(rec.play_count);
        v_entry.total_secs = v_entry.total_secs.saturating_add(rec.watched_secs);
        if v_entry.thumbnail_url.is_none() {
            v_entry.thumbnail_url = rec.thumbnail_url.clone();
        }

        for token in rec
            .title
            .split(|c: char| !c.is_alphanumeric())
            .map(str::to_ascii_lowercase)
            .filter(|w| w.len() >= 4 && !w.chars().all(|c| c.is_ascii_digit()))
            .filter(|w| !TOPIC_STOP_WORDS.contains(&w.as_str()))
        {
            *keyword_counts.entry(token).or_insert(0) += 1;
        }
    }

    summary.total_videos_watched = online_video_ids.len();
    summary.unique_channels_count = channel_acc.len();
    summary.active_days_count = active_days.len();
    summary.longest_streak_days = compute_longest_streak(&active_days);
    summary.format_split = format_split;
    summary.hourly_distribution = hourly;

    let mut peak_month_idx = 0usize;
    for (idx, &secs) in monthly_secs.iter().enumerate() {
        summary.monthly_hours[idx] = (secs as f32) / 3600.0;
        if secs > monthly_secs[peak_month_idx] {
            peak_month_idx = idx;
        }
    }
    summary.peak_month_name = MONTH_NAMES[peak_month_idx].to_owned();
    summary.peak_month_secs = monthly_secs[peak_month_idx];

    let mut peak_hour = 0u8;
    let mut peak_hour_val = 0u32;
    for (idx, &count) in hourly.iter().enumerate() {
        if count > peak_hour_val {
            peak_hour_val = count;
            peak_hour = u8::try_from(idx).unwrap_or(0);
        }
    }
    summary.peak_hour_of_day = peak_hour;
    summary.listening_persona = compute_listener_persona(peak_hour).to_owned();

    let total_f32 = (summary.total_watch_secs.max(1)) as f32;
    let mut channels: Vec<RecapChannelRank> = channel_acc
        .into_iter()
        .map(|(cid, (name, play_count, total_secs))| RecapChannelRank {
            avatar_url: channel_avatars.get(&cid).cloned(),
            channel_id: cid,
            channel_name: name,
            play_count,
            total_secs,
            share_percent: ((total_secs as f32) / total_f32 * 100.0).clamp(0.0, 100.0),
        })
        .collect();
    channels.sort_by(|a, b| {
        b.total_secs
            .cmp(&a.total_secs)
            .then_with(|| b.play_count.cmp(&a.play_count))
            .then_with(|| a.channel_name.cmp(&b.channel_name))
    });
    channels.truncate(5);
    summary.top_channels = channels;

    let mut videos: Vec<RecapVideoRank> = video_acc.into_values().collect();
    videos.sort_by(|a, b| {
        b.total_secs
            .cmp(&a.total_secs)
            .then_with(|| b.play_count.cmp(&a.play_count))
            .then_with(|| a.title.cmp(&b.title))
    });
    videos.truncate(5);
    summary.top_videos = videos;

    let mut keywords: Vec<(String, usize)> = keyword_counts.into_iter().collect();
    keywords.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    keywords.truncate(8);
    summary.top_keywords = keywords;

    summary
}

fn matches_recap_period(ts_unix: i64, period: RecapPeriod, now_unix: i64) -> bool {
    match period {
        RecapPeriod::AllTime => true,
        RecapPeriod::Last30Days => {
            let cutoff = now_unix.saturating_sub(30 * 86_400);
            ts_unix >= cutoff
        }
        RecapPeriod::Year(target_year) => {
            if ts_unix <= 0 {
                return false;
            }
            let (y, _, _, _) = utc_date_hour_from_unix(ts_unix);
            y == target_year
        }
    }
}

fn compute_longest_streak(days: &BTreeSet<i64>) -> usize {
    let mut best = 0usize;
    let mut cur = 0usize;
    let mut prev: Option<i64> = None;
    for &day in days {
        if prev == Some(day - 1) {
            cur += 1;
        } else {
            cur = 1;
        }
        if cur > best {
            best = cur;
        }
        prev = Some(day);
    }
    best
}

/// Converts Unix epoch seconds into `(year, month_0_based, day_1_based, hour_0_to_23)` in UTC
/// using Howard Hinnant's proleptic Gregorian calendar algorithm.
fn utc_date_hour_from_unix(unix_secs: i64) -> (i32, usize, u8, u8) {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);
    let hour = u8::try_from(secs_of_day / 3600).unwrap_or(0);

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    let month_idx = usize::try_from(m.saturating_sub(1)).unwrap_or(0).min(11);
    let day = u8::try_from(d).unwrap_or(1);
    (year, month_idx, day, hour)
}

fn map_local_media_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LocalMediaItem> {
    let kind_raw: String = row.get(5)?;
    let size_raw: i64 = row.get(7)?;
    let duration_raw: Option<i64> = row.get(8)?;
    let resume_raw: i64 = row.get(10)?;
    let plays_raw: i64 = row.get(11)?;
    let fav_raw: i64 = row.get(14)?;
    Ok(LocalMediaItem {
        id: row.get(0)?,
        path: row.get(1)?,
        title: row.get(2)?,
        artist: row.get(3)?,
        album: row.get(4)?,
        media_kind: LocalMediaKind::from_db_str(&kind_raw),
        extension: row.get(6)?,
        file_size_bytes: u64::try_from(size_raw.max(0)).unwrap_or(0),
        duration_secs: duration_raw.map(|v| u64::try_from(v.max(0)).unwrap_or(0)),
        modified_unix: row.get(9)?,
        resume_secs: u64::try_from(resume_raw.max(0)).unwrap_or(0),
        play_count: u64::try_from(plays_raw.max(0)).unwrap_or(0),
        last_played_unix: row.get(12)?,
        folder_path: row.get(13)?,
        is_favorite: fav_raw != 0,
    })
}
