//! Deterministic state-based and delta-state CRDT merge engine across profiles, nested folders,
//! subscriptions, playlists, watch history, and non-sensitive settings.

use std::collections::BTreeMap;

use ecclesia_tube_core::{
    AppSettings, ChannelFilterOverride, ChannelId, FolderId, HistoryEntry, PlaylistEntry,
    PlaylistId, PlaylistSummary, Profile, ProfileId, Subscription, SubscriptionFolder, VideoId,
};
use serde::{Deserialize, Serialize};

use crate::SyncError;

/// Totally ordered hybrid logical timestamp ensuring commutative, associative, and idempotent merges.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct VersionStamp {
    /// Monotonic Lamport logical clock.
    pub lamport: u64,
    /// Wall-clock tie-breaker in Unix epoch seconds.
    pub wall_unix: i64,
    /// Deterministic device identifier tie-breaker for concurrent same-clock writes.
    pub device_id: String,
}

/// Per-device monotonic Lamport logical clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalClock {
    device_id: String,
    lamport: u64,
}

impl LogicalClock {
    /// Creates a new logical clock for `device_id` starting at `0`.
    #[must_use]
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
            lamport: 0,
        }
    }

    /// Returns the device identifier associated with this clock.
    #[must_use]
    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// Returns the current Lamport counter value.
    #[must_use]
    pub const fn current(&self) -> u64 {
        self.lamport
    }

    /// Advances the clock by one and produces a fresh [`VersionStamp`].
    pub fn tick(&mut self, wall_unix: i64) -> VersionStamp {
        self.lamport = self.lamport.saturating_add(1);
        VersionStamp {
            lamport: self.lamport,
            wall_unix,
            device_id: self.device_id.clone(),
        }
    }

    /// Observes a remote Lamport counter so subsequent local ticks strictly dominate it.
    pub fn observe(&mut self, remote_lamport: u64) {
        if remote_lamport > self.lamport {
            self.lamport = remote_lamport;
        }
    }
}

/// Last-Write-Wins element record with tombstone support (`value == None` marks deletion).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LwwRecord<T> {
    /// Present payload, or `None` when deleted (tombstone).
    pub value: Option<T>,
    /// Causally ordered version stamp.
    pub stamp: VersionStamp,
}

impl<T> LwwRecord<T> {
    /// Creates a live record stamped with `stamp`.
    #[must_use]
    pub const fn live(value: T, stamp: VersionStamp) -> Self {
        Self {
            value: Some(value),
            stamp,
        }
    }

    /// Creates a tombstone deletion record stamped with `stamp`.
    #[must_use]
    pub const fn deleted(stamp: VersionStamp) -> Self {
        Self { value: None, stamp }
    }
}

/// Synced subscription payload combining channel subscription, folder list, and per-channel overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncedSubscription {
    /// Owning profile identifier.
    pub profile_id: ProfileId,
    /// Core subscription record.
    pub subscription: Subscription,
    /// Multi-folder memberships within `profile_id`.
    pub folder_ids: Vec<FolderId>,
    /// Optional per-channel playback and filter override.
    pub channel_override: Option<ChannelFilterOverride>,
}

/// Synced playlist combining LWW metadata with item-level CRDT entries so concurrent edits
/// to distinct items on two devices both survive merging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedPlaylist {
    /// Playlist title/description metadata stamped independently of item additions.
    pub summary: LwwRecord<PlaylistSummary>,
    /// Per-entry LWW map keyed by `entry_id`.
    pub items: BTreeMap<String, LwwRecord<PlaylistEntry>>,
}

/// Counts of records updated during a [`SyncState::merge`] operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MergeSummary {
    /// Profiles updated or tombstoned.
    pub profiles_merged: usize,
    /// Folders updated or tombstoned.
    pub folders_merged: usize,
    /// Subscriptions updated or tombstoned.
    pub subscriptions_merged: usize,
    /// Playlists updated or tombstoned.
    pub playlists_merged: usize,
    /// Watch history entries updated or tombstoned.
    pub history_merged: usize,
    /// Non-sensitive settings entries updated or tombstoned.
    pub settings_merged: usize,
}

impl MergeSummary {
    /// Total number of records that changed across all domains.
    #[must_use]
    pub const fn total_changes(self) -> usize {
        self.profiles_merged
            + self.folders_merged
            + self.subscriptions_merged
            + self.playlists_merged
            + self.history_merged
            + self.settings_merged
    }
}

/// Complete deterministic CRDT state synchronized across user devices.
///
/// Never stores parental lock passphrases, proxy passwords, or machine-local filesystem paths.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SyncState {
    /// Workspace profiles keyed by [`ProfileId`].
    pub profiles: BTreeMap<ProfileId, LwwRecord<Profile>>,
    /// Nested subscription folders keyed by [`FolderId`].
    pub folders: BTreeMap<FolderId, LwwRecord<SubscriptionFolder>>,
    /// Profile-scoped subscriptions keyed by `"{profile_id}::{channel_id}"`.
    pub subscriptions: BTreeMap<String, LwwRecord<SyncedSubscription>>,
    /// Local playlists with item-level CRDT merge semantics.
    pub playlists: BTreeMap<PlaylistId, SyncedPlaylist>,
    /// Watch history records keyed by [`VideoId`].
    pub history: BTreeMap<VideoId, LwwRecord<HistoryEntry>>,
    /// Non-sensitive settings leaf values keyed by dotted path (for example `"appearance.app_icon"`).
    pub settings: BTreeMap<String, LwwRecord<String>>,
}

impl SyncState {
    /// Creates an empty CRDT sync state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Canonical map key for a profile-scoped subscription.
    #[must_use]
    pub fn subscription_key(profile_id: &ProfileId, channel_id: &ChannelId) -> String {
        format!("{}::{}", profile_id.as_str(), channel_id.as_str())
    }

    /// Upserts a profile with a new logical stamp.
    pub fn put_profile(&mut self, profile: Profile, clock: &mut LogicalClock, wall_unix: i64) {
        let stamp = clock.tick(wall_unix);
        self.profiles
            .insert(profile.id.clone(), LwwRecord::live(profile, stamp));
    }

    /// Tombstones a deleted profile.
    pub fn delete_profile(
        &mut self,
        profile_id: ProfileId,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        self.profiles.insert(profile_id, LwwRecord::deleted(stamp));
    }

    /// Upserts a nested subscription folder.
    pub fn put_folder(
        &mut self,
        folder: SubscriptionFolder,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        self.folders
            .insert(folder.id.clone(), LwwRecord::live(folder, stamp));
    }

    /// Tombstones a deleted subscription folder.
    pub fn delete_folder(&mut self, folder_id: FolderId, clock: &mut LogicalClock, wall_unix: i64) {
        let stamp = clock.tick(wall_unix);
        self.folders.insert(folder_id, LwwRecord::deleted(stamp));
    }

    /// Upserts a subscription with its folder assignments and optional channel override.
    pub fn put_subscription(
        &mut self,
        sub: SyncedSubscription,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let key = Self::subscription_key(&sub.profile_id, &sub.subscription.channel_id);
        let stamp = clock.tick(wall_unix);
        self.subscriptions.insert(key, LwwRecord::live(sub, stamp));
    }

    /// Tombstones an unsubscribed channel in `profile_id`.
    pub fn delete_subscription(
        &mut self,
        profile_id: &ProfileId,
        channel_id: &ChannelId,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let key = Self::subscription_key(profile_id, channel_id);
        let stamp = clock.tick(wall_unix);
        self.subscriptions.insert(key, LwwRecord::deleted(stamp));
    }

    /// Upserts a playlist's metadata while preserving existing item records.
    pub fn put_playlist_summary(
        &mut self,
        summary: PlaylistSummary,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        let id = summary.id.clone();
        match self.playlists.get_mut(&id) {
            Some(existing) => {
                existing.summary = LwwRecord::live(summary, stamp);
            }
            None => {
                self.playlists.insert(
                    id,
                    SyncedPlaylist {
                        summary: LwwRecord::live(summary, stamp),
                        items: BTreeMap::new(),
                    },
                );
            }
        }
    }

    /// Upserts a single entry inside a synced playlist.
    pub fn put_playlist_item(
        &mut self,
        playlist_id: &PlaylistId,
        entry: PlaylistEntry,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        if let Some(playlist) = self.playlists.get_mut(playlist_id) {
            playlist
                .items
                .insert(entry.entry_id.clone(), LwwRecord::live(entry, stamp));
        }
    }

    /// Tombstones a single entry inside a synced playlist.
    pub fn delete_playlist_item(
        &mut self,
        playlist_id: &PlaylistId,
        entry_id: impl Into<String>,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        if let Some(playlist) = self.playlists.get_mut(playlist_id) {
            playlist
                .items
                .insert(entry_id.into(), LwwRecord::deleted(stamp));
        }
    }

    /// Tombstones an entire playlist.
    pub fn delete_playlist(
        &mut self,
        playlist_id: &PlaylistId,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        match self.playlists.get_mut(playlist_id) {
            Some(existing) => {
                existing.summary = LwwRecord::deleted(stamp);
            }
            None => {
                self.playlists.insert(
                    playlist_id.clone(),
                    SyncedPlaylist {
                        summary: LwwRecord::deleted(stamp),
                        items: BTreeMap::new(),
                    },
                );
            }
        }
    }

    /// Upserts a Watch History entry.
    pub fn put_history_entry(
        &mut self,
        entry: HistoryEntry,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        self.history
            .insert(entry.video.id.clone(), LwwRecord::live(entry, stamp));
    }

    /// Tombstones a removed Watch History entry.
    pub fn delete_history_entry(
        &mut self,
        video_id: VideoId,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) {
        let stamp = clock.tick(wall_unix);
        self.history.insert(video_id, LwwRecord::deleted(stamp));
    }

    /// Sets a single non-sensitive settings leaf value (encoded as JSON string).
    ///
    /// # Errors
    /// Returns [`SyncError::SensitiveKeyBlocked`] if `key` matches any parental secret, proxy
    /// credential, or machine-local path rule.
    pub fn put_setting(
        &mut self,
        key: impl Into<String>,
        value_json: impl Into<String>,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) -> Result<(), SyncError> {
        let key = key.into();
        if is_sensitive_or_local_setting_key(&key) {
            return Err(SyncError::SensitiveKeyBlocked(key));
        }
        let stamp = clock.tick(wall_unix);
        self.settings
            .insert(key, LwwRecord::live(value_json.into(), stamp));
        Ok(())
    }

    /// Records every modified non-sensitive leaf from `settings` into this CRDT state.
    ///
    /// Automatically scrubs parental lock passphrase hashes, proxy passwords, and local paths.
    ///
    /// # Errors
    /// Returns [`SyncError::Serialization`] if settings conversion fails.
    pub fn apply_app_settings(
        &mut self,
        settings: &AppSettings,
        clock: &mut LogicalClock,
        wall_unix: i64,
    ) -> Result<usize, SyncError> {
        let current_val = serde_json::to_value(settings.redacted_for_export())
            .map_err(|err| SyncError::Serialization(err.to_string()))?;
        let default_val = serde_json::to_value(AppSettings::default())
            .map_err(|err| SyncError::Serialization(err.to_string()))?;
        let parsed = diff_json_objects(&current_val, &default_val);

        let mut leaves = BTreeMap::new();
        flatten_json_leaves("", &parsed, &mut leaves);

        let mut updated = 0;
        for (key, value_json) in leaves {
            if is_sensitive_or_local_setting_key(&key) {
                continue;
            }
            let unchanged = self
                .settings
                .get(&key)
                .and_then(|rec| rec.value.as_ref())
                .is_some_and(|existing| existing == &value_json);
            if !unchanged {
                let stamp = clock.tick(wall_unix);
                self.settings
                    .insert(key, LwwRecord::live(value_json, stamp));
                updated += 1;
            }
        }
        Ok(updated)
    }

    /// Reconstructs an [`AppSettings`] snapshot by overlaying synced non-sensitive keys onto `base`.
    ///
    /// # Errors
    /// Returns [`SyncError::Serialization`] if merged values cannot deserialize cleanly.
    pub fn materialize_app_settings(&self, base: &AppSettings) -> Result<AppSettings, SyncError> {
        let mut root =
            serde_json::to_value(base).map_err(|err| SyncError::Serialization(err.to_string()))?;
        for (key, rec) in &self.settings {
            if is_sensitive_or_local_setting_key(key) {
                continue;
            }
            if let Some(ref val_json) = rec.value {
                let parsed: serde_json::Value = serde_json::from_str(val_json)
                    .map_err(|err| SyncError::Serialization(err.to_string()))?;
                set_json_path(&mut root, key, parsed);
            }
        }
        let mut settings: AppSettings = serde_json::from_value(root)
            .map_err(|err| SyncError::Serialization(err.to_string()))?;
        // Preserve local-only parental secret, proxy password, and local sync path from `base`.
        settings
            .parental
            .passphrase_hash
            .clone_from(&base.parental.passphrase_hash);
        settings.proxy.password.clone_from(&base.proxy.password);
        settings.sync.folder_path.clone_from(&base.sync.folder_path);
        Ok(settings)
    }

    /// Deterministically merges `remote` into `self` (commutative, associative, idempotent).
    pub fn merge(&mut self, remote: &Self) -> MergeSummary {
        let mut summary = MergeSummary {
            profiles_merged: merge_lww_map(&mut self.profiles, &remote.profiles),
            folders_merged: merge_lww_map(&mut self.folders, &remote.folders),
            subscriptions_merged: merge_lww_map(&mut self.subscriptions, &remote.subscriptions),
            ..MergeSummary::default()
        };

        for (pid, remote_pl) in &remote.playlists {
            match self.playlists.get_mut(pid) {
                Some(local_pl) => {
                    let mut changed = false;
                    if remote_pl.summary.stamp > local_pl.summary.stamp {
                        local_pl.summary = remote_pl.summary.clone();
                        changed = true;
                    }
                    let item_changes = merge_lww_map(&mut local_pl.items, &remote_pl.items);
                    if changed || item_changes > 0 {
                        summary.playlists_merged += 1;
                    }
                }
                None => {
                    self.playlists.insert(pid.clone(), remote_pl.clone());
                    summary.playlists_merged += 1;
                }
            }
        }

        summary.history_merged = merge_lww_map(&mut self.history, &remote.history);

        for (key, rec) in &remote.settings {
            if is_sensitive_or_local_setting_key(key) {
                continue;
            }
            let should_take = match self.settings.get(key) {
                Some(existing) => rec.stamp > existing.stamp,
                None => true,
            };
            if should_take {
                self.settings.insert(key.clone(), rec.clone());
                summary.settings_merged += 1;
            }
        }

        summary
    }

    /// Extracts a compact delta state containing only records with `stamp.lamport > since_lamport`.
    #[must_use]
    pub fn delta_since(&self, since_lamport: u64) -> Self {
        let mut delta = Self::new();
        for (k, v) in &self.profiles {
            if v.stamp.lamport > since_lamport {
                delta.profiles.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in &self.folders {
            if v.stamp.lamport > since_lamport {
                delta.folders.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in &self.subscriptions {
            if v.stamp.lamport > since_lamport {
                delta.subscriptions.insert(k.clone(), v.clone());
            }
        }
        for (pid, pl) in &self.playlists {
            let summary_newer = pl.summary.stamp.lamport > since_lamport;
            let mut newer_items = BTreeMap::new();
            for (eid, rec) in &pl.items {
                if rec.stamp.lamport > since_lamport {
                    newer_items.insert(eid.clone(), rec.clone());
                }
            }
            if summary_newer || !newer_items.is_empty() {
                delta.playlists.insert(
                    pid.clone(),
                    SyncedPlaylist {
                        summary: pl.summary.clone(),
                        items: newer_items,
                    },
                );
            }
        }
        for (k, v) in &self.history {
            if v.stamp.lamport > since_lamport {
                delta.history.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in &self.settings {
            if v.stamp.lamport > since_lamport && !is_sensitive_or_local_setting_key(k) {
                delta.settings.insert(k.clone(), v.clone());
            }
        }
        delta
    }

    /// Returns the highest Lamport clock observed across all records in this state.
    #[must_use]
    pub fn max_lamport(&self) -> u64 {
        let mut max = 0u64;
        for rec in self.profiles.values() {
            max = max.max(rec.stamp.lamport);
        }
        for rec in self.folders.values() {
            max = max.max(rec.stamp.lamport);
        }
        for rec in self.subscriptions.values() {
            max = max.max(rec.stamp.lamport);
        }
        for pl in self.playlists.values() {
            max = max.max(pl.summary.stamp.lamport);
            for rec in pl.items.values() {
                max = max.max(rec.stamp.lamport);
            }
        }
        for rec in self.history.values() {
            max = max.max(rec.stamp.lamport);
        }
        for rec in self.settings.values() {
            max = max.max(rec.stamp.lamport);
        }
        max
    }
}

/// Returns `true` if `key` refers to a parental secret, proxy credential, or machine-local path
/// that must NEVER leave the local device during multi-device sync.
#[must_use]
pub fn is_sensitive_or_local_setting_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("passphrase")
        || lower.contains("password")
        || lower.contains("secret")
        || lower.contains("private_key")
        || lower.contains("parental_lock")
        || lower.contains("custom_ca_cert_path")
        || lower.contains("external_player_path")
        || lower.contains("screenshot_folder_path")
        || lower.contains("default_output_dir")
        || lower.contains("sync.folder_path")
        || lower == "folder_path"
        || lower.starts_with("window.")
}

fn merge_lww_map<K: Ord + Clone, V: Clone>(
    local: &mut BTreeMap<K, LwwRecord<V>>,
    remote: &BTreeMap<K, LwwRecord<V>>,
) -> usize {
    let mut changes = 0;
    for (k, remote_rec) in remote {
        let should_take = match local.get(k) {
            Some(existing) => remote_rec.stamp > existing.stamp,
            None => true,
        };
        if should_take {
            local.insert(k.clone(), remote_rec.clone());
            changes += 1;
        }
    }
    changes
}

fn diff_json_objects(
    current: &serde_json::Value,
    default: &serde_json::Value,
) -> serde_json::Value {
    match (current, default) {
        (serde_json::Value::Object(cur), serde_json::Value::Object(def)) => {
            let mut out = serde_json::Map::new();
            for (k, v) in cur {
                match def.get(k) {
                    Some(dv) if dv == v => {}
                    Some(dv) if v.is_object() && dv.is_object() => {
                        let sub = diff_json_objects(v, dv);
                        if let serde_json::Value::Object(ref sub_map) = sub
                            && !sub_map.is_empty()
                        {
                            out.insert(k.clone(), sub);
                        }
                    }
                    _ => {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
            serde_json::Value::Object(out)
        }
        _ => current.clone(),
    }
}

fn flatten_json_leaves(
    prefix: &str,
    value: &serde_json::Value,
    out: &mut BTreeMap<String, String>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                if v.is_object() {
                    flatten_json_leaves(&next, v, out);
                } else if let Ok(serialized) = serde_json::to_string(v) {
                    out.insert(next, serialized);
                }
            }
        }
        other if !prefix.is_empty() => {
            if let Ok(serialized) = serde_json::to_string(other) {
                out.insert(prefix.to_owned(), serialized);
            }
        }
        _ => {}
    }
}

fn set_json_path(root: &mut serde_json::Value, dotted_path: &str, value: serde_json::Value) {
    let parts: Vec<&str> = dotted_path.split('.').collect();
    if parts.is_empty() {
        return;
    }
    let mut cursor = root;
    for part in &parts[..parts.len() - 1] {
        if !cursor.is_object() {
            *cursor = serde_json::Value::Object(serde_json::Map::new());
        }
        let serde_json::Value::Object(obj) = cursor else {
            return;
        };
        cursor = obj
            .entry((*part).to_owned())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    }
    if !cursor.is_object() {
        *cursor = serde_json::Value::Object(serde_json::Map::new());
    }
    if let (Some(last), serde_json::Value::Object(obj)) = (parts.last(), cursor) {
        obj.insert((*last).to_owned(), value);
    }
}
