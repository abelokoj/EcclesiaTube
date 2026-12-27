//! Full SQLite CRUD repositories for profiles, nested folders, subscriptions, overrides,
//! playlists, watch queue persistence, watch/search history, feed cache, transcripts, downloads,
//! and FTS5 search.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use ecclesia_tube_core::{
    AppSettings, ChannelFilterOverride, ChannelId, ChannelWatchStat, DownloadId, DownloadKind,
    DownloadRecord, DownloadStatus, FeedItem, FeedKind, FolderId, HistoryEntry, MediaQuality,
    PlaylistEntry, PlaylistId, PlaylistSummary, Profile, ProfileId, QueueItem, QueueLoopMode,
    QueueShuffleMode, SavedSearch, SearchFilters, SearchHistoryEntry, StudyNoteRecord,
    Subscription, SubscriptionFolder, TranscriptCue, VideoId, VideoSummary, WatchHistoryStats,
    WatchQueue, WorkspaceKind,
};
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value};

use crate::models::{
    DuplicatePolicy, FolderScope, FolderTreeNode, FtsEntityKind, FtsSearchHit,
    QuickBookmarkOutcome, StoredChannelOverride, StoredTranscript, WatchedRemovalPolicy,
};
use crate::schema::{ALL_CHANNELS_PROFILE_ID, LOCAL_MEDIA_PROFILE_ID};
use crate::{Store, StoreError};

impl Store {
    // ---------------------------------------------------------------------
    // Settings
    // ---------------------------------------------------------------------

    /// Loads persisted [`AppSettings`] or returns defaults when unset.
    ///
    /// # Errors
    /// Returns [`StoreError`] if stored TOML cannot be parsed or fails validation.
    pub fn load_settings(&self) -> Result<AppSettings, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT value_toml FROM kv_settings WHERE key = 'app_settings'")?;
        let raw: Option<String> = stmt.query_row([], |row| row.get(0)).optional()?;
        match raw {
            Some(text) => AppSettings::from_toml_str(&text)
                .map_err(|err| StoreError::SettingsFormat(err.to_string())),
            None => Ok(AppSettings::default()),
        }
    }

    /// Persists [`AppSettings`] atomically as omit-defaults TOML inside `kv_settings`.
    ///
    /// Parental passphrase hashes are stored exclusively in `parental_lock` and never written here.
    ///
    /// # Errors
    /// Returns [`StoreError`] on validation, serialization, or SQLite write failure.
    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), StoreError> {
        settings
            .validate()
            .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
        let serialized = settings
            .to_toml_omit_defaults()
            .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO kv_settings (key, value_toml) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value_toml = excluded.value_toml",
        )?;
        stmt.execute(params![serialized])?;
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Profiles (unlimited)
    // ---------------------------------------------------------------------

    /// Creates a new local workspace profile.
    ///
    /// # Errors
    /// Returns [`StoreError`] on constraint or SQLite write failure.
    pub fn create_profile(&self, profile: &Profile) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO profiles (id, name, badge_color_hex, is_all_channels, workspace_kind, created_at_unix)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                profile.id.as_str(),
                profile.name,
                profile.badge_color_hex,
                i64::from(profile.is_all_channels),
                profile.kind.as_str(),
                profile.created_at_unix,
            ],
        )?;
        Ok(())
    }

    /// Fetches a single workspace profile by identifier.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn get_profile(&self, id: &ProfileId) -> Result<Option<Profile>, StoreError> {
        let row: Option<(String, String, String, i64, String, i64)> = self
            .conn
            .query_row(
                "SELECT id, name, badge_color_hex, is_all_channels, workspace_kind, created_at_unix
                 FROM profiles WHERE id = ?1",
                params![id.as_str()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((raw_id, name, badge_color_hex, is_all, kind_raw, created_at_unix)) => {
                Ok(Some(Profile {
                    id: ProfileId::try_new(raw_id)?,
                    name,
                    badge_color_hex,
                    is_all_channels: is_all != 0,
                    kind: WorkspaceKind::from_db_str(&kind_raw),
                    created_at_unix,
                }))
            }
            None => Ok(None),
        }
    }

    /// Lists all configured local workspace profiles with `All Channels` first, `Local Media`
    /// second, and custom workspaces ordered by creation time.
    ///
    /// # Errors
    /// Returns [`StoreError`] if querying or validating profile rows fails.
    pub fn list_profiles(&self) -> Result<Vec<Profile>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, badge_color_hex, is_all_channels, workspace_kind, created_at_unix
             FROM profiles
             ORDER BY is_all_channels DESC,
                      CASE WHEN id = 'local-media' THEN 1 ELSE 0 END DESC,
                      created_at_unix ASC,
                      name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;

        let mut out = Vec::new();
        for row in rows {
            let (id, name, badge_color_hex, is_all_channels, kind_raw, created_at_unix) = row?;
            out.push(Profile {
                id: ProfileId::try_new(id)?,
                name,
                badge_color_hex,
                is_all_channels,
                kind: WorkspaceKind::from_db_str(&kind_raw),
                created_at_unix,
            });
        }
        Ok(out)
    }

    /// Updates a profile's display name, badge accent color, and workspace kind.
    ///
    /// # Errors
    /// Returns [`StoreError::NotFound`] if the profile does not exist.
    pub fn update_profile(&self, profile: &Profile) -> Result<(), StoreError> {
        let updated = self.conn.execute(
            "UPDATE profiles SET name = ?1, badge_color_hex = ?2, workspace_kind = ?3 WHERE id = ?4",
            params![
                profile.name,
                profile.badge_color_hex,
                profile.kind.as_str(),
                profile.id.as_str()
            ],
        )?;
        if updated == 0 {
            return Err(StoreError::NotFound(format!(
                "profile `{}` not found",
                profile.id
            )));
        }
        Ok(())
    }

    /// Deletes a custom profile and its scoped folders/subscriptions.
    ///
    /// # Errors
    /// Returns [`StoreError::ProtectedItem`] when attempting to delete `all-channels` or
    /// `local-media`, or [`StoreError::NotFound`] if the profile does not exist.
    pub fn delete_profile(&self, id: &ProfileId) -> Result<(), StoreError> {
        if id.as_str() == ALL_CHANNELS_PROFILE_ID {
            return Err(StoreError::ProtectedItem(
                "built-in All Channels profile cannot be deleted".to_owned(),
            ));
        }
        if id.as_str() == LOCAL_MEDIA_PROFILE_ID {
            return Err(StoreError::ProtectedItem(
                "built-in Local Media workspace cannot be deleted".to_owned(),
            ));
        }
        let deleted = self
            .conn
            .execute("DELETE FROM profiles WHERE id = ?1", params![id.as_str()])?;
        if deleted == 0 {
            return Err(StoreError::NotFound(format!("profile `{id}` not found")));
        }
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Nested Subscription Folders + Multi-Folder Channel Membership
    // ---------------------------------------------------------------------

    /// Creates a subscription folder at any nesting depth within a profile.
    ///
    /// # Errors
    /// Returns [`StoreError::CycleDetected`] if `parent_id` equals `id` or SQLite error if parent
    /// is missing.
    pub fn create_folder(&self, folder: &SubscriptionFolder) -> Result<(), StoreError> {
        if folder.parent_id.as_ref() == Some(&folder.id) {
            return Err(StoreError::CycleDetected(format!(
                "folder `{}` cannot be its own parent",
                folder.id
            )));
        }
        self.conn.execute(
            "INSERT INTO folders (id, profile_id, parent_id, name, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                folder.id.as_str(),
                folder.profile_id.as_str(),
                folder.parent_id.as_ref().map(FolderId::as_str),
                folder.name,
                folder.sort_order,
            ],
        )?;
        Ok(())
    }

    /// Updates a folder's parent, name, or sort order after validating the parent chain is acyclic.
    ///
    /// # Errors
    /// Returns [`StoreError::CycleDetected`] when re-parenting would introduce a cycle, or
    /// [`StoreError::NotFound`] if the folder does not exist.
    pub fn update_folder(&self, folder: &SubscriptionFolder) -> Result<(), StoreError> {
        if let Some(ref new_parent) = folder.parent_id {
            self.ensure_no_folder_cycle(&folder.id, new_parent)?;
        }
        let updated = self.conn.execute(
            "UPDATE folders SET parent_id = ?1, name = ?2, sort_order = ?3
             WHERE id = ?4 AND profile_id = ?5",
            params![
                folder.parent_id.as_ref().map(FolderId::as_str),
                folder.name,
                folder.sort_order,
                folder.id.as_str(),
                folder.profile_id.as_str(),
            ],
        )?;
        if updated == 0 {
            return Err(StoreError::NotFound(format!(
                "folder `{}` not found",
                folder.id
            )));
        }
        Ok(())
    }

    /// Deletes a folder and cascades deletion of its child folders.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite error.
    pub fn delete_folder(&self, id: &FolderId) -> Result<bool, StoreError> {
        let count = self
            .conn
            .execute("DELETE FROM folders WHERE id = ?1", params![id.as_str()])?;
        Ok(count > 0)
    }

    /// Lists all folders belonging to `profile_id` ordered by `(sort_order, name)`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation error.
    pub fn list_folders(
        &self,
        profile_id: &ProfileId,
    ) -> Result<Vec<SubscriptionFolder>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, profile_id, parent_id, name, sort_order
             FROM folders
             WHERE profile_id = ?1
             ORDER BY sort_order ASC, name ASC",
        )?;
        let rows = stmt.query_map(params![profile_id.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i32>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, pid, parent, name, sort_order) = row?;
            let parent_id = match parent {
                Some(p) => Some(FolderId::try_new(p)?),
                None => None,
            };
            out.push(SubscriptionFolder {
                id: FolderId::try_new(id)?,
                profile_id: ProfileId::try_new(pid)?,
                parent_id,
                name,
                sort_order,
            });
        }
        Ok(out)
    }

    /// Builds a nested parent-child folder tree for `profile_id`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn list_folder_tree(
        &self,
        profile_id: &ProfileId,
    ) -> Result<Vec<FolderTreeNode>, StoreError> {
        let all = self.list_folders(profile_id)?;
        let mut by_parent: BTreeMap<Option<FolderId>, Vec<SubscriptionFolder>> = BTreeMap::new();
        for folder in all {
            by_parent
                .entry(folder.parent_id.clone())
                .or_default()
                .push(folder);
        }
        Ok(build_folder_children(None, &by_parent))
    }

    /// Assigns a subscribed channel to an additional folder (supporting multi-folder membership).
    ///
    /// # Errors
    /// Returns [`StoreError`] if the subscription or folder does not exist.
    pub fn assign_channel_to_folder(
        &self,
        profile_id: &ProfileId,
        channel_id: &ChannelId,
        folder_id: &FolderId,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO subscription_folder_members (profile_id, channel_id, folder_id)
             VALUES (?1, ?2, ?3)",
            params![profile_id.as_str(), channel_id.as_str(), folder_id.as_str()],
        )?;
        self.conn.execute(
            "UPDATE subscriptions SET folder_id = COALESCE(folder_id, ?3)
             WHERE profile_id = ?1 AND channel_id = ?2",
            params![profile_id.as_str(), channel_id.as_str(), folder_id.as_str()],
        )?;
        Ok(())
    }

    /// Removes a channel from a specific folder without unsubscribing the channel.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn remove_channel_from_folder(
        &self,
        profile_id: &ProfileId,
        channel_id: &ChannelId,
        folder_id: &FolderId,
    ) -> Result<bool, StoreError> {
        let removed = self.conn.execute(
            "DELETE FROM subscription_folder_members
             WHERE profile_id = ?1 AND channel_id = ?2 AND folder_id = ?3",
            params![profile_id.as_str(), channel_id.as_str(), folder_id.as_str()],
        )?;
        // Refresh legacy primary `folder_id` if it pointed to the removed folder.
        let next_primary: Option<String> = self
            .conn
            .query_row(
                "SELECT folder_id FROM subscription_folder_members
                 WHERE profile_id = ?1 AND channel_id = ?2
                 ORDER BY folder_id ASC LIMIT 1",
                params![profile_id.as_str(), channel_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        self.conn.execute(
            "UPDATE subscriptions SET folder_id = ?3
             WHERE profile_id = ?1 AND channel_id = ?2 AND folder_id = ?4",
            params![
                profile_id.as_str(),
                channel_id.as_str(),
                next_primary,
                folder_id.as_str(),
            ],
        )?;
        Ok(removed > 0)
    }

    /// Lists all folder identifiers assigned to `channel_id` within `profile_id`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn list_channel_folders(
        &self,
        profile_id: &ProfileId,
        channel_id: &ChannelId,
    ) -> Result<Vec<FolderId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT folder_id FROM subscription_folder_members
             WHERE profile_id = ?1 AND channel_id = ?2
             ORDER BY folder_id ASC",
        )?;
        let rows = stmt.query_map(params![profile_id.as_str(), channel_id.as_str()], |row| {
            row.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(FolderId::try_new(row?)?);
        }
        Ok(out)
    }

    /// Lists subscribed channels assigned to `folder_id` (optionally including all nested child folders).
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn list_channels_in_folder(
        &self,
        profile_id: &ProfileId,
        folder_id: &FolderId,
        scope: FolderScope,
    ) -> Result<Vec<Subscription>, StoreError> {
        let target_folders: Vec<String> = match scope {
            FolderScope::DirectOnly => vec![folder_id.as_str().to_owned()],
            FolderScope::IncludeDescendants => {
                let all_folders = self.list_folders(profile_id)?;
                collect_descendant_folder_ids(folder_id, &all_folders)
            }
        };

        let placeholders: Vec<&str> = target_folders.iter().map(|_| "?").collect();
        let sql = format!(
            "SELECT DISTINCT s.channel_id, s.channel_name, s.avatar_url, s.subscriber_count, s.folder_id, s.rss_etag, s.subscribed_at_unix
             FROM subscriptions s
             INNER JOIN subscription_folder_members m
                 ON m.profile_id = s.profile_id AND m.channel_id = s.channel_id
             WHERE s.profile_id = ? AND m.folder_id IN ({})
             ORDER BY s.channel_name COLLATE NOCASE ASC",
            placeholders.join(", ")
        );
        let mut sql_params: Vec<Value> = Vec::with_capacity(target_folders.len() + 1);
        sql_params.push(Value::Text(profile_id.as_str().to_owned()));
        for fid in target_folders {
            sql_params.push(Value::Text(fid));
        }

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(sql_params), map_subscription_row)?;
        collect_subscriptions(rows)
    }

    // ---------------------------------------------------------------------
    // Subscriptions & Per-Channel Overrides
    // ---------------------------------------------------------------------

    /// Inserts or updates a channel subscription in `profile_id` and automatically cascades into
    /// the built-in `All Channels` superset profile.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn upsert_subscription(
        &self,
        profile_id: &ProfileId,
        sub: &Subscription,
    ) -> Result<(), StoreError> {
        self.upsert_subscription_single(profile_id.as_str(), sub)?;
        if profile_id.as_str() != ALL_CHANNELS_PROFILE_ID {
            let mut superset_copy = sub.clone();
            // Do not carry profile-scoped folder_id into `All Channels` where that folder doesn't belong.
            superset_copy.folder_id = None;
            self.upsert_subscription_single(ALL_CHANNELS_PROFILE_ID, &superset_copy)?;
        }
        self.upsert_fts_entry(
            FtsEntityKind::Subscription,
            sub.channel_id.as_str(),
            &sub.channel_name,
            sub.channel_id.as_str(),
        )?;
        Ok(())
    }

    /// Removes a channel subscription from `profile_id`.
    ///
    /// Unsubscribing from `All Channels` cascades across every custom profile.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn unsubscribe(
        &self,
        profile_id: &ProfileId,
        channel_id: &ChannelId,
    ) -> Result<bool, StoreError> {
        let deleted = if profile_id.as_str() == ALL_CHANNELS_PROFILE_ID {
            self.conn.execute(
                "DELETE FROM subscriptions WHERE channel_id = ?1",
                params![channel_id.as_str()],
            )?
        } else {
            self.conn.execute(
                "DELETE FROM subscriptions WHERE profile_id = ?1 AND channel_id = ?2",
                params![profile_id.as_str(), channel_id.as_str()],
            )?
        };
        let remaining: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM subscriptions WHERE channel_id = ?1",
            params![channel_id.as_str()],
            |r| r.get(0),
        )?;
        if remaining == 0 {
            self.delete_fts_entry(FtsEntityKind::Subscription, channel_id.as_str())?;
        }
        Ok(deleted > 0)
    }

    /// Lists all subscriptions for `profile_id` sorted alphabetically by channel name.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn list_subscriptions(
        &self,
        profile_id: &ProfileId,
    ) -> Result<Vec<Subscription>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT channel_id, channel_name, avatar_url, subscriber_count, folder_id, rss_etag, subscribed_at_unix
             FROM subscriptions
             WHERE profile_id = ?1
             ORDER BY channel_name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map(params![profile_id.as_str()], map_subscription_row)?;
        collect_subscriptions(rows)
    }

    /// Returns `true` if `channel_id` is subscribed inside `profile_id`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn is_subscribed(
        &self,
        profile_id: &ProfileId,
        channel_id: &ChannelId,
    ) -> Result<bool, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT 1 FROM subscriptions WHERE profile_id = ?1 AND channel_id = ?2",
        )?;
        let found: Option<i64> = stmt
            .query_row(params![profile_id.as_str(), channel_id.as_str()], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(found.is_some())
    }

    /// Saves per-channel playback speed, SponsorBlock exclusion, filter, and RSS overrides.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn set_channel_override(&self, ov: &StoredChannelOverride) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO channel_overrides (
                channel_id, playback_rate, exclude_sponsorblock, hide_shorts, hide_live,
                bypass_title_filters, bypass_duration_filters, rss_etag, rss_last_modified,
                updated_at_unix
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(channel_id) DO UPDATE SET
                playback_rate = excluded.playback_rate,
                exclude_sponsorblock = excluded.exclude_sponsorblock,
                hide_shorts = excluded.hide_shorts,
                hide_live = excluded.hide_live,
                bypass_title_filters = excluded.bypass_title_filters,
                bypass_duration_filters = excluded.bypass_duration_filters,
                rss_etag = excluded.rss_etag,
                rss_last_modified = excluded.rss_last_modified,
                updated_at_unix = excluded.updated_at_unix",
            params![
                ov.filter.channel_id.as_str(),
                ov.filter.playback_rate.map(f64::from),
                i64::from(ov.filter.exclude_sponsorblock),
                ov.filter.hide_shorts.map(i64::from),
                ov.filter.hide_live.map(i64::from),
                i64::from(ov.filter.bypass_title_filters),
                i64::from(ov.filter.bypass_duration_filters),
                ov.rss_etag,
                ov.rss_last_modified,
                ov.updated_at_unix,
            ],
        )?;
        Ok(())
    }

    /// Fetches per-channel overrides for `channel_id`, if configured.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn get_channel_override(
        &self,
        channel_id: &ChannelId,
    ) -> Result<Option<StoredChannelOverride>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT channel_id, playback_rate, exclude_sponsorblock, hide_shorts, hide_live,
                    bypass_title_filters, bypass_duration_filters, rss_etag, rss_last_modified,
                    updated_at_unix
             FROM channel_overrides
             WHERE channel_id = ?1",
        )?;
        let row = stmt
            .query_row(params![channel_id.as_str()], map_override_row)
            .optional()?;
        match row {
            Some(raw) => Ok(Some(raw_to_channel_override(raw)?)),
            None => Ok(None),
        }
    }

    /// Lists all configured per-channel override records.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn list_channel_overrides(&self) -> Result<Vec<StoredChannelOverride>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT channel_id, playback_rate, exclude_sponsorblock, hide_shorts, hide_live,
                    bypass_title_filters, bypass_duration_filters, rss_etag, rss_last_modified,
                    updated_at_unix
             FROM channel_overrides
             ORDER BY channel_id ASC",
        )?;
        let rows = stmt.query_map([], map_override_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(raw_to_channel_override(row?)?);
        }
        Ok(out)
    }

    /// Updates cached conditional HTTP `ETag` and `Last-Modified` validators for RSS polling.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn update_channel_rss_validators(
        &self,
        channel_id: &ChannelId,
        etag: Option<&str>,
        last_modified: Option<&str>,
        now_unix: i64,
    ) -> Result<(), StoreError> {
        let existing = self.get_channel_override(channel_id)?;
        let mut ov = existing.unwrap_or_else(|| StoredChannelOverride {
            filter: ChannelFilterOverride::inherit_all(channel_id.clone()),
            rss_etag: None,
            rss_last_modified: None,
            updated_at_unix: now_unix,
        });
        ov.rss_etag = etag.map(str::to_owned);
        ov.rss_last_modified = last_modified.map(str::to_owned);
        ov.updated_at_unix = now_unix;
        self.set_channel_override(&ov)?;
        self.conn.execute(
            "UPDATE subscriptions SET rss_etag = ?1 WHERE channel_id = ?2",
            params![etag, channel_id.as_str()],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Local Playlists (CRUD, ordering, deduplication, quick-bookmark)
    // ---------------------------------------------------------------------

    /// Creates a new local or bookmarked playlist.
    ///
    /// # Errors
    /// Returns [`StoreError`] on constraint or SQLite write failure.
    pub fn create_playlist(&self, summary: &PlaylistSummary) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO playlists (id, title, description, is_local, is_protected, updated_at_unix)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                summary.id.as_str(),
                summary.title,
                summary.description,
                i64::from(summary.is_local),
                i64::from(summary.is_protected),
                summary.updated_at_unix,
            ],
        )?;
        self.upsert_fts_entry(
            FtsEntityKind::Playlist,
            summary.id.as_str(),
            &summary.title,
            &summary.description,
        )?;
        Ok(())
    }

    /// Fetches metadata and live item count for a single playlist.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn get_playlist(&self, id: &PlaylistId) -> Result<Option<PlaylistSummary>, StoreError> {
        let row: Option<(String, String, String, i64, i64, i64, i64)> = self
            .conn
            .query_row(
                "SELECT p.id, p.title, p.description, p.is_local, p.is_protected, p.updated_at_unix,
                        (SELECT COUNT(*) FROM playlist_items i WHERE i.playlist_id = p.id)
                 FROM playlists p
                 WHERE p.id = ?1",
                params![id.as_str()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((raw_id, title, description, is_local, is_protected, updated_at_unix, count)) => {
                Ok(Some(PlaylistSummary {
                    id: PlaylistId::try_new(raw_id)?,
                    title,
                    description,
                    item_count: usize::try_from(count.max(0)).unwrap_or(0),
                    thumbnail_url: None,
                    is_local: is_local != 0,
                    is_protected: is_protected != 0,
                    updated_at_unix,
                }))
            }
            None => Ok(None),
        }
    }

    /// Lists all playlists with live item counts, ordered by protected status then updated time.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn list_playlists(&self) -> Result<Vec<PlaylistSummary>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.title, p.description, p.is_local, p.is_protected, p.updated_at_unix,
                    (SELECT COUNT(*) FROM playlist_items i WHERE i.playlist_id = p.id)
             FROM playlists p
             ORDER BY p.is_protected DESC, p.updated_at_unix DESC, p.title COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)? != 0,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, title, description, is_local, is_protected, updated_at_unix, count) = row?;
            out.push(PlaylistSummary {
                id: PlaylistId::try_new(id)?,
                title,
                description,
                item_count: usize::try_from(count.max(0)).unwrap_or(0),
                thumbnail_url: None,
                is_local,
                is_protected,
                updated_at_unix,
            });
        }
        Ok(out)
    }

    /// Updates a playlist's title and description.
    ///
    /// # Errors
    /// Returns [`StoreError::NotFound`] if the playlist does not exist.
    pub fn update_playlist_meta(
        &self,
        id: &PlaylistId,
        title: &str,
        description: &str,
        now_unix: i64,
    ) -> Result<(), StoreError> {
        let updated = self.conn.execute(
            "UPDATE playlists SET title = ?1, description = ?2, updated_at_unix = ?3 WHERE id = ?4",
            params![title, description, now_unix, id.as_str()],
        )?;
        if updated == 0 {
            return Err(StoreError::NotFound(format!("playlist `{id}` not found")));
        }
        self.upsert_fts_entry(FtsEntityKind::Playlist, id.as_str(), title, description)?;
        Ok(())
    }

    /// Deletes a non-protected playlist and all of its entries.
    ///
    /// # Errors
    /// Returns [`StoreError::ProtectedItem`] for built-in protected playlists (`favorites`,
    /// `watch-later`) or [`StoreError::NotFound`] if missing.
    pub fn delete_playlist(&self, id: &PlaylistId) -> Result<(), StoreError> {
        let protected: Option<i64> = self
            .conn
            .query_row(
                "SELECT is_protected FROM playlists WHERE id = ?1",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        match protected {
            None => return Err(StoreError::NotFound(format!("playlist `{id}` not found"))),
            Some(flag) if flag != 0 => {
                return Err(StoreError::ProtectedItem(format!(
                    "protected playlist `{id}` cannot be deleted"
                )));
            }
            Some(_) => {}
        }
        self.conn
            .execute("DELETE FROM playlists WHERE id = ?1", params![id.as_str()])?;
        self.delete_fts_entry(FtsEntityKind::Playlist, id.as_str())?;
        Ok(())
    }

    /// Adds a video entry to a playlist honoring `duplicate_policy`. Returns `true` if inserted.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn add_playlist_item(
        &self,
        playlist_id: &PlaylistId,
        entry: &PlaylistEntry,
        duplicate_policy: DuplicatePolicy,
    ) -> Result<bool, StoreError> {
        if matches!(duplicate_policy, DuplicatePolicy::SkipIfPresent) {
            let exists: Option<i64> = self
                .conn
                .query_row(
                    "SELECT 1 FROM playlist_items WHERE playlist_id = ?1 AND video_id = ?2 LIMIT 1",
                    params![playlist_id.as_str(), entry.video.id.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_some() {
                return Ok(false);
            }
        }

        let next_pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_items WHERE playlist_id = ?1",
            params![playlist_id.as_str()],
            |r| r.get(0),
        )?;

        self.conn.execute(
            "INSERT INTO playlist_items (
                entry_id, playlist_id, video_id, title, channel_id, channel_name,
                duration_secs, thumbnail_url, position, added_at_unix
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                entry.entry_id,
                playlist_id.as_str(),
                entry.video.id.as_str(),
                entry.video.title,
                entry.video.channel_id.as_str(),
                entry.video.channel_name,
                entry.video.duration_secs.map(u64_to_i64),
                entry.video.thumbnail_url,
                next_pos,
                entry.added_at_unix,
            ],
        )?;
        self.conn.execute(
            "UPDATE playlists SET updated_at_unix = ?1 WHERE id = ?2",
            params![entry.added_at_unix, playlist_id.as_str()],
        )?;
        Ok(true)
    }

    /// Lists ordered entries inside `playlist_id`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn list_playlist_items(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<Vec<PlaylistEntry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT entry_id, video_id, title, channel_id, channel_name,
                    duration_secs, thumbnail_url, position, added_at_unix
             FROM playlist_items
             WHERE playlist_id = ?1
             ORDER BY position ASC, added_at_unix ASC",
        )?;
        let rows = stmt.query_map(params![playlist_id.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                entry_id,
                video_id,
                title,
                channel_id,
                channel_name,
                duration_secs,
                thumbnail_url,
                position,
                added_at_unix,
            ) = row?;
            out.push(PlaylistEntry {
                entry_id,
                video: VideoSummary {
                    id: VideoId::try_new(video_id)?,
                    title,
                    channel_id: ChannelId::try_new(channel_id)?,
                    channel_name,
                    duration_secs: duration_secs.map(i64_to_u64),
                    view_count: None,
                    published_unix: None,
                    thumbnail_url,
                    kind: FeedKind::Videos,
                    is_live: false,
                    is_upcoming: false,
                },
                position: usize::try_from(position.max(0)).unwrap_or(0),
                added_at_unix,
            });
        }
        Ok(out)
    }

    /// Removes an entry by `entry_id` and re-compacts positions cleanly.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn remove_playlist_item(
        &self,
        playlist_id: &PlaylistId,
        entry_id: &str,
    ) -> Result<bool, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM playlist_items WHERE playlist_id = ?1 AND entry_id = ?2",
            params![playlist_id.as_str(), entry_id],
        )?;
        if deleted > 0 {
            self.recompact_playlist_positions(playlist_id)?;
        }
        Ok(deleted > 0)
    }

    /// Moves a playlist item from `from_pos` to `to_pos` and persists the compacted ordering.
    ///
    /// # Errors
    /// Returns [`StoreError::NotFound`] when indices are outside the playlist length.
    pub fn reorder_playlist_item(
        &self,
        playlist_id: &PlaylistId,
        from_pos: usize,
        to_pos: usize,
        now_unix: i64,
    ) -> Result<(), StoreError> {
        let mut items = self.list_playlist_items(playlist_id)?;
        if from_pos >= items.len() || to_pos >= items.len() {
            return Err(StoreError::NotFound(format!(
                "playlist `{playlist_id}` index out of bounds ({from_pos} -> {to_pos}, len {})",
                items.len()
            )));
        }
        let moved = items.remove(from_pos);
        items.insert(to_pos, moved);
        for (pos, item) in items.iter().enumerate() {
            self.conn.execute(
                "UPDATE playlist_items SET position = ?1 WHERE entry_id = ?2",
                params![usize_to_i64(pos), item.entry_id],
            )?;
        }
        self.conn.execute(
            "UPDATE playlists SET updated_at_unix = ?1 WHERE id = ?2",
            params![now_unix, playlist_id.as_str()],
        )?;
        Ok(())
    }

    /// Removes duplicate `video_id` rows from `playlist_id`, preserving the earliest occurrence.
    ///
    /// Returns the number of duplicate entries removed.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn deduplicate_playlist(
        &self,
        playlist_id: &PlaylistId,
        now_unix: i64,
    ) -> Result<usize, StoreError> {
        let items = self.list_playlist_items(playlist_id)?;
        let mut seen = BTreeSet::new();
        let mut removed = 0;
        for item in items {
            if !seen.insert(item.video.id) {
                self.conn.execute(
                    "DELETE FROM playlist_items WHERE entry_id = ?1",
                    params![item.entry_id],
                )?;
                removed += 1;
            }
        }
        if removed > 0 {
            self.recompact_playlist_positions(playlist_id)?;
            self.conn.execute(
                "UPDATE playlists SET updated_at_unix = ?1 WHERE id = ?2",
                params![now_unix, playlist_id.as_str()],
            )?;
        }
        Ok(removed)
    }

    /// Removes watched entries from `playlist_id` according to `policy` and returns count removed.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn remove_watched_from_playlist(
        &self,
        playlist_id: &PlaylistId,
        policy: WatchedRemovalPolicy,
        now_unix: i64,
    ) -> Result<usize, StoreError> {
        let watched_set = match policy {
            WatchedRemovalPolicy::FullyWatchedOnly { completion_percent } => {
                self.watched_video_ids(completion_percent)?
            }
            WatchedRemovalPolicy::AnyWatchProgress => self.watched_video_ids(0)?,
        };
        let items = self.list_playlist_items(playlist_id)?;
        let mut removed = 0;
        for item in items {
            if watched_set.contains(&item.video.id) {
                self.conn.execute(
                    "DELETE FROM playlist_items WHERE entry_id = ?1",
                    params![item.entry_id],
                )?;
                removed += 1;
            }
        }
        if removed > 0 {
            self.recompact_playlist_positions(playlist_id)?;
            self.conn.execute(
                "UPDATE playlists SET updated_at_unix = ?1 WHERE id = ?2",
                params![now_unix, playlist_id.as_str()],
            )?;
        }
        Ok(removed)
    }

    /// Toggles `video` inside the designated quick-bookmark playlist.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the target playlist does not exist or write fails.
    pub fn quick_bookmark_video(
        &self,
        video: &VideoSummary,
        target_playlist_id: &PlaylistId,
        now_unix: i64,
    ) -> Result<QuickBookmarkOutcome, StoreError> {
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT entry_id FROM playlist_items
                 WHERE playlist_id = ?1 AND video_id = ?2
                 ORDER BY position ASC LIMIT 1",
                params![target_playlist_id.as_str(), video.id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(entry_id) = existing {
            self.remove_playlist_item(target_playlist_id, &entry_id)?;
            return Ok(QuickBookmarkOutcome::Removed);
        }

        let entry = PlaylistEntry {
            entry_id: format!(
                "qb-{}-{}-{}",
                target_playlist_id.as_str(),
                video.id.as_str(),
                now_unix
            ),
            video: video.clone(),
            position: 0,
            added_at_unix: now_unix,
        };
        self.add_playlist_item(target_playlist_id, &entry, DuplicatePolicy::SkipIfPresent)?;
        Ok(QuickBookmarkOutcome::Added)
    }

    /// Returns every playlist identifier currently containing `video_id`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn playlists_containing_video(
        &self,
        video_id: &VideoId,
    ) -> Result<Vec<PlaylistId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT playlist_id FROM playlist_items WHERE video_id = ?1 ORDER BY playlist_id ASC",
        )?;
        let rows = stmt.query_map(params![video_id.as_str()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(PlaylistId::try_new(row?)?);
        }
        Ok(out)
    }

    // ---------------------------------------------------------------------
    // Ephemeral Watch Queue Session Persistence
    // ---------------------------------------------------------------------

    /// Saves the active [`WatchQueue`] session snapshot so restarts preserve queue state.
    ///
    /// # Errors
    /// Returns [`StoreError`] on serialization or SQLite write failure.
    pub fn save_watch_queue(&self, queue: &WatchQueue, now_unix: i64) -> Result<(), StoreError> {
        self.with_savepoint("save_watch_queue", || {
            {
                let mut del = self.conn.prepare_cached("DELETE FROM watch_queue_items")?;
                del.execute([])?;
            }
            {
                let mut ins = self.conn.prepare_cached(
                    "INSERT INTO watch_queue_items (position, queue_item_id, video_json, source_label, enqueued_at_unix)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                for (pos, item) in queue.items().iter().enumerate() {
                    let video_json = serde_json::to_string(&item.video)
                        .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
                    ins.execute(params![
                        usize_to_i64(pos),
                        item.queue_item_id,
                        video_json,
                        item.source_label,
                        item.enqueued_at_unix,
                    ])?;
                }
            }
            let mut meta = self.conn.prepare_cached(
                "INSERT INTO watch_queue_meta (id, current_index, loop_mode, shuffle_mode, updated_at_unix)
                 VALUES (1, ?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                     current_index = excluded.current_index,
                     loop_mode = excluded.loop_mode,
                     shuffle_mode = excluded.shuffle_mode,
                     updated_at_unix = excluded.updated_at_unix",
            )?;
            meta.execute(params![
                queue.current_index().map(usize_to_i64),
                loop_mode_to_str(queue.loop_mode()),
                shuffle_mode_to_str(queue.shuffle_mode()),
                now_unix,
            ])?;
            Ok(())
        })
    }

    /// Loads the persisted [`WatchQueue`] session snapshot (empty queue when unset).
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite read or JSON parse failure.
    pub fn load_watch_queue(&self) -> Result<WatchQueue, StoreError> {
        let meta: Option<(Option<i64>, String, String)> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT current_index, loop_mode, shuffle_mode FROM watch_queue_meta WHERE id = 1",
            )?;
            stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?
        };

        let mut stmt = self.conn.prepare_cached(
            "SELECT queue_item_id, video_json, source_label, enqueued_at_unix
             FROM watch_queue_items
             ORDER BY position ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut items = Vec::new();
        for row in rows {
            let (queue_item_id, video_json, source_label, enqueued_at_unix) = row?;
            let video: VideoSummary = serde_json::from_str(&video_json)
                .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
            items.push(QueueItem {
                queue_item_id,
                video,
                enqueued_at_unix,
                source_label,
            });
        }

        let (current_index, loop_mode, shuffle_mode) = match meta {
            Some((idx, loop_raw, shuf_raw)) => (
                idx.and_then(|v| usize::try_from(v).ok()),
                loop_mode_from_str(&loop_raw),
                shuffle_mode_from_str(&shuf_raw),
            ),
            None => (None, QueueLoopMode::Off, QueueShuffleMode::Linear),
        };

        Ok(WatchQueue::from_persisted(
            items,
            current_index,
            loop_mode,
            shuffle_mode,
        ))
    }

    /// Clears the persisted watch queue session tables.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn clear_watch_queue(&self) -> Result<(), StoreError> {
        self.conn.execute("DELETE FROM watch_queue_items", [])?;
        self.conn.execute("DELETE FROM watch_queue_meta", [])?;
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Watch History (position tracking, resume threshold, hide-watched, auto-prune)
    // ---------------------------------------------------------------------

    /// Inserts or updates a watch history entry and synchronizes its FTS5 index record.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn record_watch_history(&self, entry: &HistoryEntry) -> Result<(), StoreError> {
        self.with_savepoint("record_watch_history", || {
            {
                let mut stmt = self.conn.prepare_cached(
                    "INSERT INTO history (
                        video_id, title, channel_id, channel_name, duration_secs, thumbnail_url,
                        progress_secs, watched_at_unix, last_playlist_id,
                        published_unix, view_count, feed_kind, is_live, is_upcoming
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                     ON CONFLICT(video_id) DO UPDATE SET
                        title = excluded.title,
                        channel_id = excluded.channel_id,
                        channel_name = excluded.channel_name,
                        duration_secs = COALESCE(excluded.duration_secs, history.duration_secs),
                        thumbnail_url = COALESCE(excluded.thumbnail_url, history.thumbnail_url),
                        progress_secs = excluded.progress_secs,
                        watched_at_unix = excluded.watched_at_unix,
                        last_playlist_id = COALESCE(excluded.last_playlist_id, history.last_playlist_id),
                        published_unix = COALESCE(excluded.published_unix, history.published_unix),
                        view_count = COALESCE(excluded.view_count, history.view_count),
                        feed_kind = excluded.feed_kind,
                        is_live = excluded.is_live,
                        is_upcoming = excluded.is_upcoming",
                )?;
                stmt.execute(params![
                    entry.video.id.as_str(),
                    entry.video.title,
                    entry.video.channel_id.as_str(),
                    entry.video.channel_name,
                    entry.video.duration_secs.map(u64_to_i64),
                    entry.video.thumbnail_url,
                    u64_to_i64(entry.progress_secs),
                    entry.watched_at_unix,
                    entry.last_playlist_id.as_ref().map(PlaylistId::as_str),
                    entry.video.published_unix,
                    entry.video.view_count.map(u64_to_i64),
                    feed_kind_to_str(entry.video.kind),
                    i64::from(entry.video.is_live),
                    i64::from(entry.video.is_upcoming),
                ])?;
            }
            self.upsert_fts_entry(
                FtsEntityKind::History,
                entry.video.id.as_str(),
                &entry.video.title,
                &entry.video.channel_name,
            )?;
            Ok(())
        })
    }

    /// Updates saved resume position for an existing history entry. Returns `true` if present.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn update_watch_progress(
        &self,
        video_id: &VideoId,
        progress_secs: u64,
        watched_at_unix: i64,
    ) -> Result<bool, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE history SET progress_secs = ?1, watched_at_unix = ?2 WHERE video_id = ?3",
        )?;
        let updated = stmt.execute(params![
            u64_to_i64(progress_secs),
            watched_at_unix,
            video_id.as_str()
        ])?;
        Ok(updated > 0)
    }

    /// Fetches a single watch history entry by `video_id`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn get_history_entry(
        &self,
        video_id: &VideoId,
    ) -> Result<Option<HistoryEntry>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT video_id, title, channel_id, channel_name, duration_secs, thumbnail_url,
                    progress_secs, watched_at_unix, last_playlist_id,
                    published_unix, view_count, feed_kind, is_live, is_upcoming
             FROM history
             WHERE video_id = ?1",
        )?;
        let raw = stmt
            .query_row(params![video_id.as_str()], map_history_row)
            .optional()?;
        match raw {
            Some(row) => Ok(Some(raw_to_history_entry(row)?)),
            None => Ok(None),
        }
    }

    /// Computes whether playback should resume from a saved position honoring `threshold_secs`
    /// and leaving at least `end_margin_secs` before video completion.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn resume_position_secs(
        &self,
        video_id: &VideoId,
        threshold_secs: u64,
        end_margin_secs: u64,
    ) -> Result<Option<u64>, StoreError> {
        let Some(entry) = self.get_history_entry(video_id)? else {
            return Ok(None);
        };
        if entry.progress_secs < threshold_secs {
            return Ok(None);
        }
        if let Some(duration) = entry.video.duration_secs
            && entry.progress_secs.saturating_add(end_margin_secs) >= duration
        {
            return Ok(None);
        }
        Ok(Some(entry.progress_secs))
    }

    /// Returns `true` when `video_id` meets or exceeds `completion_percent` in Watch History.
    ///
    /// Passing `completion_percent == 0` treats any recorded history row as watched.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn is_video_watched(
        &self,
        video_id: &VideoId,
        completion_percent: u8,
    ) -> Result<bool, StoreError> {
        let Some(entry) = self.get_history_entry(video_id)? else {
            return Ok(false);
        };
        Ok(meets_completion_threshold(
            entry.progress_secs,
            entry.video.duration_secs,
            completion_percent,
        ))
    }

    /// Returns the set of all watched [`VideoId`]s meeting `completion_percent` (`0` = any row).
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn watched_video_ids(
        &self,
        completion_percent: u8,
    ) -> Result<BTreeSet<VideoId>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT video_id, progress_secs, duration_secs FROM history
             WHERE progress_secs > 0 OR ?1 = 0",
        )?;
        let rows = stmt.query_map(params![i64::from(completion_percent)], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
            ))
        })?;
        let mut out = BTreeSet::new();
        for row in rows {
            let (raw_id, progress, duration) = row?;
            if meets_completion_threshold(
                i64_to_u64(progress),
                duration.map(i64_to_u64),
                completion_percent,
            ) {
                out.insert(VideoId::try_new(raw_id)?);
            }
        }
        Ok(out)
    }

    /// Lists paginated Watch History entries newest-first, optionally filtered by substring `query`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn list_history(
        &self,
        query: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryEntry>, StoreError> {
        let trimmed = query.map(str::trim).filter(|q| !q.is_empty());
        let mut out = Vec::with_capacity(limit.min(512));
        if let Some(q) = trimmed {
            let pattern = format!("%{q}%");
            let mut stmt = self.conn.prepare_cached(
                "SELECT video_id, title, channel_id, channel_name, duration_secs, thumbnail_url,
                        progress_secs, watched_at_unix, last_playlist_id,
                        published_unix, view_count, feed_kind, is_live, is_upcoming
                 FROM history
                 WHERE title LIKE ?1 COLLATE NOCASE OR channel_name LIKE ?1 COLLATE NOCASE
                 ORDER BY watched_at_unix DESC
                 LIMIT ?2 OFFSET ?3",
            )?;
            let rows = stmt.query_map(
                params![pattern, usize_to_i64(limit), usize_to_i64(offset)],
                map_history_row,
            )?;
            for row in rows {
                out.push(raw_to_history_entry(row?)?);
            }
        } else {
            let mut stmt = self.conn.prepare_cached(
                "SELECT video_id, title, channel_id, channel_name, duration_secs, thumbnail_url,
                        progress_secs, watched_at_unix, last_playlist_id,
                        published_unix, view_count, feed_kind, is_live, is_upcoming
                 FROM history
                 ORDER BY watched_at_unix DESC
                 LIMIT ?1 OFFSET ?2",
            )?;
            let rows = stmt.query_map(
                params![usize_to_i64(limit), usize_to_i64(offset)],
                map_history_row,
            )?;
            for row in rows {
                out.push(raw_to_history_entry(row?)?);
            }
        }
        Ok(out)
    }

    /// Deletes a single Watch History entry and removes its FTS5 record.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn delete_history_entry(&self, video_id: &VideoId) -> Result<bool, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM history WHERE video_id = ?1",
            params![video_id.as_str()],
        )?;
        if deleted > 0 {
            self.delete_fts_entry(FtsEntityKind::History, video_id.as_str())?;
        }
        Ok(deleted > 0)
    }

    /// Removes Watch History entries watched strictly before `cutoff_unix` and cleans FTS5 rows.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn prune_history_older_than(&self, cutoff_unix: i64) -> Result<usize, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT video_id FROM history WHERE watched_at_unix < ?1")?;
        let ids: Vec<String> = stmt
            .query_map(params![cutoff_unix], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let deleted = self.conn.execute(
            "DELETE FROM history WHERE watched_at_unix < ?1",
            params![cutoff_unix],
        )?;
        for id in ids {
            self.delete_fts_entry(FtsEntityKind::History, &id)?;
        }
        Ok(deleted)
    }

    /// Wipes all local Watch History entries and clears their FTS5 index rows.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn clear_history(&self) -> Result<usize, StoreError> {
        let deleted = self.conn.execute("DELETE FROM history", [])?;
        self.conn.execute(
            "DELETE FROM library_fts WHERE entity_kind = ?1",
            params![FtsEntityKind::History.as_str()],
        )?;
        Ok(deleted)
    }

    /// Computes local-only aggregated Watch History statistics and top watched channels.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query or identifier validation failure.
    pub fn watch_history_stats(&self) -> Result<WatchHistoryStats, StoreError> {
        let (total_videos, completed_videos, total_watch_secs, total_duration_secs): (
            i64,
            i64,
            i64,
            i64,
        ) = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT
                    COUNT(*),
                    COALESCE(SUM(CASE
                        WHEN duration_secs IS NOT NULL AND duration_secs > 0
                             AND progress_secs * 100 >= duration_secs * 90 THEN 1
                        ELSE 0
                    END), 0),
                    COALESCE(SUM(CASE WHEN progress_secs > 0 THEN progress_secs ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN duration_secs IS NOT NULL AND duration_secs > 0 THEN duration_secs ELSE 0 END), 0)
                 FROM history",
            )?;
            stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        };

        let mut stmt = self.conn.prepare_cached(
            "SELECT
                channel_id,
                MAX(channel_name),
                COUNT(*) AS videos_watched,
                COALESCE(SUM(CASE WHEN progress_secs > 0 THEN progress_secs ELSE 0 END), 0) AS total_watch_secs
             FROM history
             GROUP BY channel_id
             ORDER BY total_watch_secs DESC, videos_watched DESC, channel_id ASC
             LIMIT 10",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut top_channels = Vec::with_capacity(10);
        for row in rows {
            let (raw_cid, channel_name, videos_watched, watch_secs) = row?;
            top_channels.push(ChannelWatchStat {
                channel_id: ChannelId::try_new(raw_cid)?,
                channel_name,
                videos_watched: i64_to_u64(videos_watched),
                total_watch_secs: i64_to_u64(watch_secs),
            });
        }

        Ok(WatchHistoryStats {
            total_videos: i64_to_u64(total_videos),
            completed_videos: i64_to_u64(completed_videos),
            total_watch_secs: i64_to_u64(total_watch_secs),
            total_duration_secs: i64_to_u64(total_duration_secs),
            top_channels,
        })
    }

    // ---------------------------------------------------------------------
    // Study Notes & Saved Searches (Schema v3)
    // ---------------------------------------------------------------------

    /// Inserts or updates a timestamped video study note and updates its FTS5 index row.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn upsert_study_note(&self, note: &StudyNoteRecord) -> Result<(), StoreError> {
        self.with_savepoint("upsert_study_note", || {
            {
                let mut stmt = self.conn.prepare_cached(
                    "INSERT INTO study_notes (
                        id, video_id, video_title, timestamp_secs, body, created_at_unix, updated_at_unix
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(id) DO UPDATE SET
                        video_id = excluded.video_id,
                        video_title = excluded.video_title,
                        timestamp_secs = excluded.timestamp_secs,
                        body = excluded.body,
                        updated_at_unix = excluded.updated_at_unix",
                )?;
                stmt.execute(params![
                    note.id,
                    note.video_id.as_str(),
                    note.video_title,
                    u64_to_i64(note.timestamp_secs),
                    note.body,
                    note.created_at_unix,
                    note.updated_at_unix,
                ])?;
            }
            let title = if note.video_title.trim().is_empty() {
                note.video_id.as_str()
            } else {
                note.video_title.as_str()
            };
            self.upsert_fts_entry(FtsEntityKind::StudyNote, &note.id, title, &note.body)?;
            Ok(())
        })
    }

    /// Fetches a single timestamped study note by identifier.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn get_study_note(&self, id: &str) -> Result<Option<StudyNoteRecord>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, video_id, video_title, timestamp_secs, body, created_at_unix, updated_at_unix
             FROM study_notes WHERE id = ?1",
        )?;
        let raw = stmt.query_row(params![id], map_study_note_row).optional()?;
        match raw {
            Some(row) => Ok(Some(raw_to_study_note(row)?)),
            None => Ok(None),
        }
    }

    /// Lists study notes for `video_id` ordered by timestamp ascending, or all study notes
    /// ordered by most recently updated when `video_id` is `None`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or identifier validation failure.
    pub fn list_study_notes(
        &self,
        video_id: Option<&VideoId>,
    ) -> Result<Vec<StudyNoteRecord>, StoreError> {
        let mut out = Vec::new();
        if let Some(vid) = video_id {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, video_id, video_title, timestamp_secs, body, created_at_unix, updated_at_unix
                 FROM study_notes
                 WHERE video_id = ?1
                 ORDER BY timestamp_secs ASC, created_at_unix ASC",
            )?;
            let rows = stmt.query_map(params![vid.as_str()], map_study_note_row)?;
            for row in rows {
                out.push(raw_to_study_note(row?)?);
            }
        } else {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, video_id, video_title, timestamp_secs, body, created_at_unix, updated_at_unix
                 FROM study_notes
                 ORDER BY updated_at_unix DESC, video_id ASC, timestamp_secs ASC",
            )?;
            let rows = stmt.query_map([], map_study_note_row)?;
            for row in rows {
                out.push(raw_to_study_note(row?)?);
            }
        }
        Ok(out)
    }

    /// Deletes a study note by identifier and removes its FTS5 record.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn delete_study_note(&self, id: &str) -> Result<bool, StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM study_notes WHERE id = ?1", params![id])?;
        if deleted > 0 {
            self.delete_fts_entry(FtsEntityKind::StudyNote, id)?;
        }
        Ok(deleted > 0)
    }

    /// Exports study notes (for one video or all videos) as clean Markdown with timestamp links.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn export_study_notes_markdown(
        &self,
        video_id: Option<&VideoId>,
    ) -> Result<String, StoreError> {
        let notes = self.list_study_notes(video_id)?;
        let mut out = String::from("# Study Notes\n");
        if notes.is_empty() {
            return Ok(out);
        }

        let mut by_video: BTreeMap<VideoId, Vec<StudyNoteRecord>> = BTreeMap::new();
        for note in notes {
            by_video
                .entry(note.video_id.clone())
                .or_default()
                .push(note);
        }

        out.push('\n');
        for (vid, mut list) in by_video {
            list.sort_by_key(|n| (n.timestamp_secs, n.created_at_unix));
            let heading = list
                .iter()
                .find(|n| !n.video_title.trim().is_empty())
                .map_or(vid.as_str(), |n| n.video_title.as_str());
            let _ = writeln!(out, "## {heading} (`{vid}`)\n");
            for note in &list {
                let ts = format_timestamp_hms(note.timestamp_secs);
                let url = format!(
                    "https://www.youtube.com/watch?v={vid}&t={}s",
                    note.timestamp_secs
                );
                let _ = writeln!(out, "- **[{ts}]({url})** {}", note.body.trim());
            }
            out.push('\n');
        }
        Ok(out)
    }

    /// Inserts or updates a saved search query preset with structured filters.
    ///
    /// # Errors
    /// Returns [`StoreError`] on filter serialization or SQLite write failure.
    pub fn save_search(&self, saved: &SavedSearch) -> Result<(), StoreError> {
        let filters_json = serde_json::to_string(&saved.filters)
            .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO saved_searches (id, label, query, filters_json, created_at_unix)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                query = excluded.query,
                filters_json = excluded.filters_json,
                created_at_unix = excluded.created_at_unix",
        )?;
        stmt.execute(params![
            saved.id,
            saved.label,
            saved.query,
            filters_json,
            saved.created_at_unix,
        ])?;
        Ok(())
    }

    /// Fetches a single saved search preset by identifier.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or JSON parse failure.
    pub fn get_saved_search(&self, id: &str) -> Result<Option<SavedSearch>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, label, query, filters_json, created_at_unix
             FROM saved_searches WHERE id = ?1",
        )?;
        let raw: Option<(String, String, String, String, i64)> = stmt
            .query_row(params![id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        match raw {
            Some((id, label, query, filters_json, created_at_unix)) => {
                let filters: SearchFilters = serde_json::from_str(&filters_json)
                    .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
                Ok(Some(SavedSearch {
                    id,
                    label,
                    query,
                    filters,
                    created_at_unix,
                }))
            }
            None => Ok(None),
        }
    }

    /// Lists all saved search presets newest-first.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or JSON parse failure.
    pub fn list_saved_searches(&self) -> Result<Vec<SavedSearch>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, label, query, filters_json, created_at_unix
             FROM saved_searches
             ORDER BY created_at_unix DESC, id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, label, query, filters_json, created_at_unix) = row?;
            let filters: SearchFilters = serde_json::from_str(&filters_json)
                .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
            out.push(SavedSearch {
                id,
                label,
                query,
                filters,
                created_at_unix,
            });
        }
        Ok(out)
    }

    /// Deletes a saved search preset by identifier.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn delete_saved_search(&self, id: &str) -> Result<bool, StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM saved_searches WHERE id = ?1", params![id])?;
        Ok(deleted > 0)
    }

    // ---------------------------------------------------------------------
    // Search History
    // ---------------------------------------------------------------------

    /// Records or refreshes a search query in local search history.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn record_search_query(&self, query: &str, now_unix: i64) -> Result<(), StoreError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO search_history (query, updated_at_unix) VALUES (?1, ?2)
             ON CONFLICT(query) DO UPDATE SET updated_at_unix = excluded.updated_at_unix",
            params![trimmed, now_unix],
        )?;
        Ok(())
    }

    /// Lists recent search queries newest-first, optionally matching a case-insensitive `prefix`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite query failure.
    pub fn list_search_history(
        &self,
        prefix: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHistoryEntry>, StoreError> {
        let trimmed = prefix.map(str::trim).filter(|p| !p.is_empty());
        let mut out = Vec::new();
        if let Some(pref) = trimmed {
            let pattern = format!("{pref}%");
            let mut stmt = self.conn.prepare(
                "SELECT query, updated_at_unix FROM search_history
                 WHERE query LIKE ?1 COLLATE NOCASE
                 ORDER BY updated_at_unix DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![pattern, usize_to_i64(limit)], |r| {
                Ok(SearchHistoryEntry {
                    query: r.get(0)?,
                    updated_at_unix: r.get(1)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT query, updated_at_unix FROM search_history
                 ORDER BY updated_at_unix DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![usize_to_i64(limit)], |r| {
                Ok(SearchHistoryEntry {
                    query: r.get(0)?,
                    updated_at_unix: r.get(1)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Deletes a single query from local search history.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn delete_search_query(&self, query: &str) -> Result<bool, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM search_history WHERE query = ?1",
            params![query],
        )?;
        Ok(deleted > 0)
    }

    /// Wipes all saved local search queries.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn clear_search_history(&self) -> Result<usize, StoreError> {
        Ok(self.conn.execute("DELETE FROM search_history", [])?)
    }

    // ---------------------------------------------------------------------
    // Cached Feeds & Transcripts
    // ---------------------------------------------------------------------

    /// Upserts a batch of cached feed items for `(channel_id, kind)`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on serialization or SQLite write failure.
    pub fn upsert_feed_cache(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
        items: &[FeedItem],
        fetched_at_unix: i64,
    ) -> Result<usize, StoreError> {
        if items.is_empty() {
            return Ok(0);
        }
        let kind_tag = feed_kind_to_str(kind);
        self.with_savepoint("upsert_feed_cache", || {
            let mut stmt = self.conn.prepare_cached(
                "INSERT INTO feed_cache (channel_id, feed_kind, video_id, payload_json, published_unix, fetched_at_unix)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(channel_id, feed_kind, video_id) DO UPDATE SET
                     payload_json = excluded.payload_json,
                     published_unix = excluded.published_unix,
                     fetched_at_unix = excluded.fetched_at_unix",
            )?;
            for item in items {
                let payload_json = serde_json::to_string(item)
                    .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
                let published_unix = item.video.published_unix.unwrap_or(0);
                stmt.execute(params![
                    channel_id.as_str(),
                    kind_tag,
                    item.video.id.as_str(),
                    payload_json,
                    published_unix,
                    fetched_at_unix,
                ])?;
            }
            Ok(items.len())
        })
    }

    /// Queries cached feed items across `channel_ids` ordered newest-first.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or JSON parse failure.
    pub fn list_cached_feed(
        &self,
        channel_ids: &[ChannelId],
        kind: FeedKind,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FeedItem>, StoreError> {
        if channel_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders: Vec<&str> = channel_ids.iter().map(|_| "?").collect();
        let sql = format!(
            "SELECT payload_json FROM feed_cache
             WHERE feed_kind = ? AND channel_id IN ({})
             ORDER BY published_unix DESC, fetched_at_unix DESC
             LIMIT ? OFFSET ?",
            placeholders.join(", ")
        );
        let mut sql_params: Vec<Value> = Vec::with_capacity(channel_ids.len() + 3);
        sql_params.push(Value::Text(feed_kind_to_str(kind).to_owned()));
        for cid in channel_ids {
            sql_params.push(Value::Text(cid.as_str().to_owned()));
        }
        sql_params.push(Value::Integer(usize_to_i64(limit)));
        sql_params.push(Value::Integer(usize_to_i64(offset)));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(sql_params), |r| r.get::<_, String>(0))?;
        let mut out = Vec::with_capacity(limit.min(512));
        for row in rows {
            let json = row?;
            let item: FeedItem = serde_json::from_str(&json)
                .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
            out.push(item);
        }
        Ok(out)
    }

    /// Removes stale feed cache rows fetched before `cutoff_unix`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn prune_feed_cache_older_than(&self, cutoff_unix: i64) -> Result<usize, StoreError> {
        Ok(self.conn.execute(
            "DELETE FROM feed_cache WHERE fetched_at_unix < ?1",
            params![cutoff_unix],
        )?)
    }

    /// Saves a cached video transcript and indexes its full text into FTS5.
    ///
    /// # Errors
    /// Returns [`StoreError`] on serialization or SQLite write failure.
    pub fn save_transcript(
        &self,
        video_id: &VideoId,
        language_code: &str,
        video_title: &str,
        cues: &[TranscriptCue],
        now_unix: i64,
    ) -> Result<(), StoreError> {
        let cues_json = serde_json::to_string(cues)
            .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
        let full_text: String = cues
            .iter()
            .map(|c| c.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        self.conn.execute(
            "INSERT INTO transcripts (video_id, language_code, video_title, cues_json, full_text, updated_at_unix)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(video_id) DO UPDATE SET
                 language_code = excluded.language_code,
                 video_title = excluded.video_title,
                 cues_json = excluded.cues_json,
                 full_text = excluded.full_text,
                 updated_at_unix = excluded.updated_at_unix",
            params![
                video_id.as_str(),
                language_code,
                video_title,
                cues_json,
                full_text,
                now_unix,
            ],
        )?;
        self.upsert_fts_entry(
            FtsEntityKind::Transcript,
            video_id.as_str(),
            video_title,
            &full_text,
        )?;
        Ok(())
    }

    /// Loads a cached transcript by `video_id`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query or JSON parse failure.
    pub fn load_transcript(
        &self,
        video_id: &VideoId,
    ) -> Result<Option<StoredTranscript>, StoreError> {
        let row: Option<(String, String, String, String, String, i64)> = self
            .conn
            .query_row(
                "SELECT video_id, language_code, video_title, cues_json, full_text, updated_at_unix
                 FROM transcripts WHERE video_id = ?1",
                params![video_id.as_str()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((raw_id, language_code, video_title, cues_json, full_text, updated_at_unix)) => {
                let cues: Vec<TranscriptCue> = serde_json::from_str(&cues_json)
                    .map_err(|err| StoreError::SettingsFormat(err.to_string()))?;
                Ok(Some(StoredTranscript {
                    video_id: VideoId::try_new(raw_id)?,
                    language_code,
                    video_title,
                    cues,
                    full_text,
                    updated_at_unix,
                }))
            }
            None => Ok(None),
        }
    }

    /// Deletes a cached transcript and clears its FTS5 entry.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn delete_transcript(&self, video_id: &VideoId) -> Result<bool, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM transcripts WHERE video_id = ?1",
            params![video_id.as_str()],
        )?;
        if deleted > 0 {
            self.delete_fts_entry(FtsEntityKind::Transcript, video_id.as_str())?;
        }
        Ok(deleted > 0)
    }

    // ---------------------------------------------------------------------
    // Offline Download Records
    // ---------------------------------------------------------------------

    /// Inserts or updates a persistent offline download record.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn upsert_download(
        &self,
        record: &DownloadRecord,
        now_unix: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO downloads (
                id, video_id, title, kind, quality, status,
                bytes_downloaded, total_bytes, output_path, error_message, updated_at_unix
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                kind = excluded.kind,
                quality = excluded.quality,
                status = excluded.status,
                bytes_downloaded = excluded.bytes_downloaded,
                total_bytes = excluded.total_bytes,
                output_path = excluded.output_path,
                error_message = excluded.error_message,
                updated_at_unix = excluded.updated_at_unix",
            params![
                record.id.as_str(),
                record.video_id.as_str(),
                record.title,
                download_kind_to_str(record.kind),
                media_quality_to_str(record.quality),
                download_status_to_str(record.status),
                u64_to_i64(record.bytes_downloaded),
                record.total_bytes.map(u64_to_i64),
                record.output_path,
                record.error_message,
                now_unix,
            ],
        )?;
        Ok(())
    }

    /// Fetches a single download record by identifier.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn get_download(&self, id: &DownloadId) -> Result<Option<DownloadRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, video_id, title, kind, quality, status,
                    bytes_downloaded, total_bytes, output_path, error_message
             FROM downloads WHERE id = ?1",
        )?;
        let raw = stmt
            .query_row(params![id.as_str()], map_download_row)
            .optional()?;
        match raw {
            Some(row) => Ok(Some(raw_to_download_record(row)?)),
            None => Ok(None),
        }
    }

    /// Lists download records newest-first, optionally filtered by `status_filter`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on query failure.
    pub fn list_downloads(
        &self,
        status_filter: Option<DownloadStatus>,
    ) -> Result<Vec<DownloadRecord>, StoreError> {
        let mut out = Vec::new();
        if let Some(status) = status_filter {
            let mut stmt = self.conn.prepare(
                "SELECT id, video_id, title, kind, quality, status,
                        bytes_downloaded, total_bytes, output_path, error_message
                 FROM downloads
                 WHERE status = ?1
                 ORDER BY updated_at_unix DESC",
            )?;
            let rows = stmt.query_map(params![download_status_to_str(status)], map_download_row)?;
            for row in rows {
                out.push(raw_to_download_record(row?)?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, video_id, title, kind, quality, status,
                        bytes_downloaded, total_bytes, output_path, error_message
                 FROM downloads
                 ORDER BY updated_at_unix DESC",
            )?;
            let rows = stmt.query_map([], map_download_row)?;
            for row in rows {
                out.push(raw_to_download_record(row?)?);
            }
        }
        Ok(out)
    }

    /// Deletes a download record by identifier.
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite failure.
    pub fn delete_download(&self, id: &DownloadId) -> Result<bool, StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM downloads WHERE id = ?1", params![id.as_str()])?;
        Ok(deleted > 0)
    }

    // ---------------------------------------------------------------------
    // FTS5 Full-Text Index (History, Subscriptions, Playlists, Transcripts)
    // ---------------------------------------------------------------------

    /// Indexes text into the FTS5 full-text library index (`library_fts`).
    ///
    /// # Errors
    /// Returns [`StoreError`] on SQLite write failure.
    pub fn index_fts_entry(
        &self,
        entity_kind: &str,
        entity_id: &str,
        title: &str,
        body: &str,
    ) -> Result<(), StoreError> {
        {
            let mut del = self.conn.prepare_cached(
                "DELETE FROM library_fts WHERE entity_kind = ?1 AND entity_id = ?2",
            )?;
            del.execute(params![entity_kind, entity_id])?;
        }
        let mut ins = self.conn.prepare_cached(
            "INSERT INTO library_fts (entity_kind, entity_id, title, body) VALUES (?1, ?2, ?3, ?4)",
        )?;
        ins.execute(params![entity_kind, entity_id, title, body])?;
        Ok(())
    }

    /// Queries the FTS5 index and returns matching `(entity_kind, entity_id, title)` tuples.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the FTS5 query fails.
    pub fn search_fts(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(String, String, String)>, StoreError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT entity_kind, entity_id, title
             FROM library_fts
             WHERE library_fts MATCH ?1
             ORDER BY rank
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![query, usize_to_i64(limit)], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        let mut results = Vec::with_capacity(limit.min(256));
        for row in rows {
            results.push(row?);
        }
        Ok(results)
    }

    /// Queries FTS5 across selected [`FtsEntityKind`] buckets (empty `kinds` searches all buckets).
    ///
    /// # Errors
    /// Returns [`StoreError`] on invalid FTS query or SQLite failure.
    pub fn search_fts_scoped(
        &self,
        query: &str,
        kinds: &[FtsEntityKind],
        limit: usize,
    ) -> Result<Vec<FtsSearchHit>, StoreError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        if kinds.is_empty() {
            for (kind_tag, entity_id, title) in self.search_fts(query, limit)? {
                if let Some(kind) = FtsEntityKind::from_tag(&kind_tag) {
                    out.push(FtsSearchHit {
                        kind,
                        entity_id,
                        title,
                    });
                }
            }
            return Ok(out);
        }

        let placeholders: Vec<&str> = kinds.iter().map(|_| "?").collect();
        let sql = format!(
            "SELECT entity_kind, entity_id, title
             FROM library_fts
             WHERE library_fts MATCH ? AND entity_kind IN ({})
             ORDER BY rank
             LIMIT ?",
            placeholders.join(", ")
        );
        let mut sql_params: Vec<Value> = Vec::with_capacity(kinds.len() + 2);
        sql_params.push(Value::Text(query.to_owned()));
        for kind in kinds {
            sql_params.push(Value::Text(kind.as_str().to_owned()));
        }
        sql_params.push(Value::Integer(usize_to_i64(limit)));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(sql_params), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (kind_tag, entity_id, title) = row?;
            if let Some(kind) = FtsEntityKind::from_tag(&kind_tag) {
                out.push(FtsSearchHit {
                    kind,
                    entity_id,
                    title,
                });
            }
        }
        Ok(out)
    }

    // ---------------------------------------------------------------------
    // Internal helpers
    // ---------------------------------------------------------------------

    fn with_savepoint<T, F>(&self, name: &str, f: F) -> Result<T, StoreError>
    where
        F: FnOnce() -> Result<T, StoreError>,
    {
        self.conn.execute_batch(&format!("SAVEPOINT {name}"))?;
        match f() {
            Ok(val) => {
                self.conn
                    .execute_batch(&format!("RELEASE SAVEPOINT {name}"))?;
                Ok(val)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(&format!(
                    "ROLLBACK TO SAVEPOINT {name}; RELEASE SAVEPOINT {name}"
                ));
                Err(err)
            }
        }
    }

    pub(crate) fn upsert_fts_entry(
        &self,
        kind: FtsEntityKind,
        entity_id: &str,
        title: &str,
        body: &str,
    ) -> Result<(), StoreError> {
        self.index_fts_entry(kind.as_str(), entity_id, title, body)
    }

    pub(crate) fn delete_fts_entry(
        &self,
        kind: FtsEntityKind,
        entity_id: &str,
    ) -> Result<(), StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("DELETE FROM library_fts WHERE entity_kind = ?1 AND entity_id = ?2")?;
        stmt.execute(params![kind.as_str(), entity_id])?;
        Ok(())
    }

    fn upsert_subscription_single(
        &self,
        profile_id: &str,
        sub: &Subscription,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO subscriptions (
                profile_id, channel_id, channel_name, avatar_url, subscriber_count, folder_id, rss_etag, subscribed_at_unix
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(profile_id, channel_id) DO UPDATE SET
                channel_name = excluded.channel_name,
                avatar_url = COALESCE(excluded.avatar_url, subscriptions.avatar_url),
                subscriber_count = COALESCE(excluded.subscriber_count, subscriptions.subscriber_count),
                folder_id = COALESCE(excluded.folder_id, subscriptions.folder_id),
                rss_etag = COALESCE(excluded.rss_etag, subscriptions.rss_etag)",
            params![
                profile_id,
                sub.channel_id.as_str(),
                sub.channel_name,
                sub.avatar_url,
                sub.subscriber_count
                    .map(|c| i64::try_from(c).unwrap_or(i64::MAX)),
                sub.folder_id.as_ref().map(FolderId::as_str),
                sub.rss_etag,
                sub.subscribed_at_unix,
            ],
        )?;
        if let Some(ref fid) = sub.folder_id {
            self.conn.execute(
                "INSERT OR IGNORE INTO subscription_folder_members (profile_id, channel_id, folder_id)
                 VALUES (?1, ?2, ?3)",
                params![profile_id, sub.channel_id.as_str(), fid.as_str()],
            )?;
        }
        Ok(())
    }

    fn ensure_no_folder_cycle(
        &self,
        folder_id: &FolderId,
        candidate_parent: &FolderId,
    ) -> Result<(), StoreError> {
        let mut cursor = Some(candidate_parent.as_str().to_owned());
        let mut hops = 0usize;
        while let Some(current) = cursor {
            if current == folder_id.as_str() {
                return Err(StoreError::CycleDetected(format!(
                    "setting parent `{candidate_parent}` on folder `{folder_id}` creates a cycle"
                )));
            }
            hops += 1;
            if hops > 512 {
                return Err(StoreError::CycleDetected(
                    "folder hierarchy exceeds maximum nesting depth".to_owned(),
                ));
            }
            cursor = self
                .conn
                .query_row(
                    "SELECT parent_id FROM folders WHERE id = ?1",
                    params![current],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
        }
        Ok(())
    }

    fn recompact_playlist_positions(&self, playlist_id: &PlaylistId) -> Result<(), StoreError> {
        self.with_savepoint("recompact_playlist_positions", || {
            let ids: Vec<String> = {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT entry_id FROM playlist_items WHERE playlist_id = ?1 ORDER BY position ASC, added_at_unix ASC",
                )?;
                let mapped = stmt.query_map(params![playlist_id.as_str()], |r| r.get(0))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            };
            let mut upd = self
                .conn
                .prepare_cached("UPDATE playlist_items SET position = ?1 WHERE entry_id = ?2")?;
            for (idx, entry_id) in ids.into_iter().enumerate() {
                upd.execute(params![usize_to_i64(idx), entry_id])?;
            }
            Ok(())
        })
    }
}

type RawSubscriptionRow = (
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
    i64,
);

fn map_subscription_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawSubscriptionRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
    ))
}

fn collect_subscriptions<F>(
    rows: rusqlite::MappedRows<'_, F>,
) -> Result<Vec<Subscription>, StoreError>
where
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<RawSubscriptionRow>,
{
    let mut out = Vec::new();
    for row in rows {
        let (
            channel_id,
            channel_name,
            avatar_url,
            subscriber_count,
            folder_id,
            rss_etag,
            subscribed_at_unix,
        ) = row?;
        let folder_id = match folder_id {
            Some(fid) => Some(FolderId::try_new(fid)?),
            None => None,
        };
        out.push(Subscription {
            channel_id: ChannelId::try_new(channel_id)?,
            channel_name,
            avatar_url,
            subscriber_count: subscriber_count.and_then(|c| u64::try_from(c).ok()),
            folder_id,
            rss_etag,
            subscribed_at_unix,
        });
    }
    Ok(out)
}

type RawOverrideRow = (
    String,
    Option<f64>,
    i64,
    Option<i64>,
    Option<i64>,
    i64,
    i64,
    Option<String>,
    Option<String>,
    i64,
);

fn map_override_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawOverrideRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
    ))
}

fn raw_to_channel_override(raw: RawOverrideRow) -> Result<StoredChannelOverride, StoreError> {
    let (
        channel_id,
        playback_rate,
        exclude_sponsorblock,
        hide_shorts,
        hide_live,
        bypass_title_filters,
        bypass_duration_filters,
        rss_etag,
        rss_last_modified,
        updated_at_unix,
    ) = raw;
    Ok(StoredChannelOverride {
        filter: ChannelFilterOverride {
            channel_id: ChannelId::try_new(channel_id)?,
            playback_rate: playback_rate.map(|v| v as f32),
            exclude_sponsorblock: exclude_sponsorblock != 0,
            hide_shorts: hide_shorts.map(|v| v != 0),
            hide_live: hide_live.map(|v| v != 0),
            bypass_title_filters: bypass_title_filters != 0,
            bypass_duration_filters: bypass_duration_filters != 0,
        },
        rss_etag,
        rss_last_modified,
        updated_at_unix,
    })
}

type RawHistoryRow = (
    String,
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    i64,
    i64,
    Option<String>,
    Option<i64>,
    Option<i64>,
    String,
    i64,
    i64,
);

fn map_history_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawHistoryRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
        r.get(12)?,
        r.get(13)?,
    ))
}

fn raw_to_history_entry(raw: RawHistoryRow) -> Result<HistoryEntry, StoreError> {
    let (
        video_id,
        title,
        channel_id,
        channel_name,
        duration_secs,
        thumbnail_url,
        progress_secs,
        watched_at_unix,
        last_playlist_id,
        published_unix,
        view_count,
        feed_kind,
        is_live,
        is_upcoming,
    ) = raw;
    let last_playlist_id = match last_playlist_id {
        Some(pid) => Some(PlaylistId::try_new(pid)?),
        None => None,
    };
    Ok(HistoryEntry {
        video: VideoSummary {
            id: VideoId::try_new(video_id)?,
            title,
            channel_id: ChannelId::try_new(channel_id)?,
            channel_name,
            duration_secs: duration_secs.map(i64_to_u64),
            view_count: view_count.map(i64_to_u64),
            published_unix,
            thumbnail_url,
            kind: feed_kind_from_str(&feed_kind),
            is_live: is_live != 0,
            is_upcoming: is_upcoming != 0,
        },
        progress_secs: i64_to_u64(progress_secs),
        watched_at_unix,
        last_playlist_id,
    })
}

type RawDownloadRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<String>,
    Option<String>,
);

fn map_download_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawDownloadRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
    ))
}

fn raw_to_download_record(raw: RawDownloadRow) -> Result<DownloadRecord, StoreError> {
    let (
        id,
        video_id,
        title,
        kind,
        quality,
        status,
        bytes_downloaded,
        total_bytes,
        output_path,
        error_message,
    ) = raw;
    Ok(DownloadRecord {
        id: DownloadId::try_new(id)?,
        video_id: VideoId::try_new(video_id)?,
        title,
        kind: download_kind_from_str(&kind),
        quality: media_quality_from_str(&quality),
        status: download_status_from_str(&status),
        bytes_downloaded: i64_to_u64(bytes_downloaded),
        total_bytes: total_bytes.map(i64_to_u64),
        output_path,
        error_message,
    })
}

type RawStudyNoteRow = (String, String, String, i64, String, i64, i64);

fn map_study_note_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawStudyNoteRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
    ))
}

fn raw_to_study_note(raw: RawStudyNoteRow) -> Result<StudyNoteRecord, StoreError> {
    let (id, video_id, video_title, timestamp_secs, body, created_at_unix, updated_at_unix) = raw;
    Ok(StudyNoteRecord {
        id,
        video_id: VideoId::try_new(video_id)?,
        video_title,
        timestamp_secs: i64_to_u64(timestamp_secs),
        body,
        created_at_unix,
        updated_at_unix,
    })
}

fn format_timestamp_hms(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn build_folder_children(
    parent: Option<&FolderId>,
    by_parent: &BTreeMap<Option<FolderId>, Vec<SubscriptionFolder>>,
) -> Vec<FolderTreeNode> {
    let key = parent.cloned();
    let Some(list) = by_parent.get(&key) else {
        return Vec::new();
    };
    list.iter()
        .map(|folder| FolderTreeNode {
            children: build_folder_children(Some(&folder.id), by_parent),
            folder: folder.clone(),
        })
        .collect()
}

fn collect_descendant_folder_ids(
    root: &FolderId,
    all_folders: &[SubscriptionFolder],
) -> Vec<String> {
    let mut visited = BTreeSet::new();
    let mut stack = vec![root.clone()];
    let mut out = Vec::new();
    while let Some(curr) = stack.pop() {
        if !visited.insert(curr.clone()) {
            continue;
        }
        out.push(curr.as_str().to_owned());
        for folder in all_folders {
            if folder.parent_id.as_ref() == Some(&curr) {
                stack.push(folder.id.clone());
            }
        }
    }
    out
}

fn meets_completion_threshold(
    progress_secs: u64,
    duration_secs: Option<u64>,
    completion_percent: u8,
) -> bool {
    if completion_percent == 0 {
        return true;
    }
    let Some(duration) = duration_secs else {
        return progress_secs > 0;
    };
    if duration == 0 {
        return true;
    }
    let lhs = u128::from(progress_secs).saturating_mul(100);
    let rhs = u128::from(duration).saturating_mul(u128::from(completion_percent));
    lhs >= rhs
}

fn u64_to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn usize_to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn i64_to_u64(value: i64) -> u64 {
    u64::try_from(value.max(0)).unwrap_or(0)
}

fn feed_kind_to_str(kind: FeedKind) -> &'static str {
    match kind {
        FeedKind::Videos => "videos",
        FeedKind::Shorts => "shorts",
        FeedKind::Live => "live",
        FeedKind::Posts => "posts",
    }
}

fn feed_kind_from_str(raw: &str) -> FeedKind {
    match raw {
        "shorts" => FeedKind::Shorts,
        "live" => FeedKind::Live,
        "posts" => FeedKind::Posts,
        _ => FeedKind::Videos,
    }
}

fn loop_mode_to_str(mode: QueueLoopMode) -> &'static str {
    match mode {
        QueueLoopMode::Off => "off",
        QueueLoopMode::RepeatAll => "repeat-all",
        QueueLoopMode::RepeatOne => "repeat-one",
    }
}

fn loop_mode_from_str(raw: &str) -> QueueLoopMode {
    match raw {
        "repeat-all" => QueueLoopMode::RepeatAll,
        "repeat-one" => QueueLoopMode::RepeatOne,
        _ => QueueLoopMode::Off,
    }
}

fn shuffle_mode_to_str(mode: QueueShuffleMode) -> &'static str {
    match mode {
        QueueShuffleMode::Linear => "linear",
        QueueShuffleMode::Shuffled => "shuffled",
    }
}

fn shuffle_mode_from_str(raw: &str) -> QueueShuffleMode {
    match raw {
        "shuffled" => QueueShuffleMode::Shuffled,
        _ => QueueShuffleMode::Linear,
    }
}

fn download_kind_to_str(kind: DownloadKind) -> &'static str {
    match kind {
        DownloadKind::VideoAndAudio => "video-and-audio",
        DownloadKind::AudioOnly => "audio-only",
        DownloadKind::SubtitlesOnly => "subtitles-only",
    }
}

fn download_kind_from_str(raw: &str) -> DownloadKind {
    match raw {
        "audio-only" => DownloadKind::AudioOnly,
        "subtitles-only" => DownloadKind::SubtitlesOnly,
        _ => DownloadKind::VideoAndAudio,
    }
}

fn media_quality_to_str(quality: MediaQuality) -> &'static str {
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

fn media_quality_from_str(raw: &str) -> MediaQuality {
    match raw {
        "144p" => MediaQuality::P144,
        "240p" => MediaQuality::P240,
        "360p" => MediaQuality::P360,
        "480p" => MediaQuality::P480,
        "720p" => MediaQuality::P720,
        "1080p" => MediaQuality::P1080,
        "1440p" => MediaQuality::P1440,
        "2160p" => MediaQuality::P2160,
        _ => MediaQuality::Auto,
    }
}

fn download_status_to_str(status: DownloadStatus) -> &'static str {
    match status {
        DownloadStatus::Queued => "queued",
        DownloadStatus::Downloading => "downloading",
        DownloadStatus::Muxing => "muxing",
        DownloadStatus::Paused => "paused",
        DownloadStatus::Completed => "completed",
        DownloadStatus::Failed => "failed",
        DownloadStatus::Cancelled => "cancelled",
    }
}

fn download_status_from_str(raw: &str) -> DownloadStatus {
    match raw {
        "downloading" => DownloadStatus::Downloading,
        "muxing" => DownloadStatus::Muxing,
        "paused" => DownloadStatus::Paused,
        "completed" => DownloadStatus::Completed,
        "failed" => DownloadStatus::Failed,
        "cancelled" => DownloadStatus::Cancelled,
        _ => DownloadStatus::Queued,
    }
}
