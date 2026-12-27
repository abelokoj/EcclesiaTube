//! Versioned SQLite WAL schema definitions and transactional migrations.

use rusqlite::{Connection, OptionalExtension, params};

use crate::StoreError;

/// Current SQLite schema revision applied by [`crate::Store::open`].
pub const SCHEMA_VERSION: i64 = 5;

/// Built-in superset profile identifier containing all subscriptions across every workspace.
pub const ALL_CHANNELS_PROFILE_ID: &str = "all-channels";

/// Built-in dedicated local media workspace identifier for videos, music, and audio files on disk.
pub const LOCAL_MEDIA_PROFILE_ID: &str = "local-media";

/// Built-in protected Favorites playlist identifier.
pub const FAVORITES_PLAYLIST_ID: &str = "favorites";

/// Built-in protected Watch Later playlist identifier.
pub const WATCH_LATER_PLAYLIST_ID: &str = "watch-later";

const MIGRATION_V1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    badge_color_hex TEXT NOT NULL,
    is_all_channels INTEGER NOT NULL DEFAULT 0,
    created_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS folders (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    parent_id TEXT REFERENCES folders(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_folders_profile ON folders(profile_id, parent_id, sort_order);

CREATE TABLE IF NOT EXISTS subscriptions (
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    channel_id TEXT NOT NULL,
    channel_name TEXT NOT NULL,
    avatar_url TEXT,
    subscriber_count INTEGER,
    folder_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
    rss_etag TEXT,
    subscribed_at_unix INTEGER NOT NULL,
    PRIMARY KEY (profile_id, channel_id)
);
CREATE INDEX IF NOT EXISTS idx_subscriptions_channel ON subscriptions(channel_id);

CREATE TABLE IF NOT EXISTS history (
    video_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    channel_name TEXT NOT NULL,
    duration_secs INTEGER,
    thumbnail_url TEXT,
    progress_secs INTEGER NOT NULL DEFAULT 0,
    watched_at_unix INTEGER NOT NULL,
    last_playlist_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_history_watched_at ON history(watched_at_unix DESC);

CREATE TABLE IF NOT EXISTS playlists (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    is_local INTEGER NOT NULL DEFAULT 1,
    is_protected INTEGER NOT NULL DEFAULT 0,
    updated_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS playlist_items (
    entry_id TEXT PRIMARY KEY,
    playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    video_id TEXT NOT NULL,
    title TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    channel_name TEXT NOT NULL,
    duration_secs INTEGER,
    thumbnail_url TEXT,
    position INTEGER NOT NULL,
    added_at_unix INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_playlist_items_order ON playlist_items(playlist_id, position);

CREATE TABLE IF NOT EXISTS search_history (
    query TEXT PRIMARY KEY,
    updated_at_unix INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_search_history_updated ON search_history(updated_at_unix DESC);

CREATE TABLE IF NOT EXISTS feed_cache (
    channel_id TEXT NOT NULL,
    feed_kind TEXT NOT NULL,
    video_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    published_unix INTEGER NOT NULL DEFAULT 0,
    fetched_at_unix INTEGER NOT NULL,
    PRIMARY KEY (channel_id, feed_kind, video_id)
);
CREATE INDEX IF NOT EXISTS idx_feed_cache_recent ON feed_cache(feed_kind, published_unix DESC);

CREATE TABLE IF NOT EXISTS downloads (
    id TEXT PRIMARY KEY,
    video_id TEXT NOT NULL,
    title TEXT NOT NULL,
    kind TEXT NOT NULL,
    quality TEXT NOT NULL,
    status TEXT NOT NULL,
    bytes_downloaded INTEGER NOT NULL DEFAULT 0,
    total_bytes INTEGER,
    output_path TEXT,
    error_message TEXT,
    updated_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS installed_packs (
    pack_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    version TEXT NOT NULL,
    sha256_hex TEXT NOT NULL,
    install_dir TEXT NOT NULL,
    installed_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS kv_settings (
    key TEXT PRIMARY KEY,
    value_toml TEXT NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS library_fts USING fts5(
    entity_kind,
    entity_id,
    title,
    body,
    tokenize = 'unicode61'
);
"#;

const MIGRATION_V2_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS subscription_folder_members (
    profile_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    PRIMARY KEY (profile_id, channel_id, folder_id),
    FOREIGN KEY (profile_id, channel_id)
        REFERENCES subscriptions(profile_id, channel_id)
        ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_sub_folder_members_folder
    ON subscription_folder_members(folder_id);

CREATE TABLE IF NOT EXISTS channel_overrides (
    channel_id TEXT PRIMARY KEY,
    playback_rate REAL,
    exclude_sponsorblock INTEGER NOT NULL DEFAULT 0,
    hide_shorts INTEGER,
    hide_live INTEGER,
    bypass_title_filters INTEGER NOT NULL DEFAULT 0,
    bypass_duration_filters INTEGER NOT NULL DEFAULT 0,
    rss_etag TEXT,
    rss_last_modified TEXT,
    updated_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS watch_queue_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    current_index INTEGER,
    loop_mode TEXT NOT NULL DEFAULT 'off',
    shuffle_mode TEXT NOT NULL DEFAULT 'linear',
    updated_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS watch_queue_items (
    position INTEGER PRIMARY KEY,
    queue_item_id TEXT NOT NULL UNIQUE,
    video_json TEXT NOT NULL,
    source_label TEXT,
    enqueued_at_unix INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS transcripts (
    video_id TEXT PRIMARY KEY,
    language_code TEXT NOT NULL,
    video_title TEXT NOT NULL,
    cues_json TEXT NOT NULL,
    full_text TEXT NOT NULL,
    updated_at_unix INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_transcripts_updated ON transcripts(updated_at_unix DESC);

CREATE TABLE IF NOT EXISTS parental_lock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    passphrase_hash TEXT NOT NULL,
    failed_attempts INTEGER NOT NULL DEFAULT 0,
    locked_until_unix INTEGER,
    updated_at_unix INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_subscriptions_profile_name
    ON subscriptions(profile_id, channel_name);
CREATE INDEX IF NOT EXISTS idx_playlist_items_video
    ON playlist_items(video_id);
CREATE INDEX IF NOT EXISTS idx_downloads_status_updated
    ON downloads(status, updated_at_unix DESC);
"#;

const MIGRATION_V3_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS study_notes (
    id TEXT PRIMARY KEY,
    video_id TEXT NOT NULL,
    video_title TEXT NOT NULL DEFAULT '',
    timestamp_secs INTEGER NOT NULL DEFAULT 0,
    body TEXT NOT NULL,
    created_at_unix INTEGER NOT NULL,
    updated_at_unix INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_study_notes_video_ts
    ON study_notes(video_id, timestamp_secs ASC, created_at_unix ASC);
CREATE INDEX IF NOT EXISTS idx_study_notes_updated
    ON study_notes(updated_at_unix DESC);

CREATE TABLE IF NOT EXISTS saved_searches (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL DEFAULT '',
    query TEXT NOT NULL,
    filters_json TEXT NOT NULL,
    created_at_unix INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_saved_searches_created
    ON saved_searches(created_at_unix DESC);
"#;

const MIGRATION_V4_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS local_media_folders (
    path TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    media_filter TEXT NOT NULL DEFAULT 'all',
    added_at_unix INTEGER NOT NULL,
    last_scanned_unix INTEGER
);

CREATE TABLE IF NOT EXISTS local_media_items (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    artist TEXT NOT NULL DEFAULT '',
    album TEXT NOT NULL DEFAULT '',
    media_kind TEXT NOT NULL DEFAULT 'video',
    extension TEXT NOT NULL DEFAULT '',
    file_size_bytes INTEGER NOT NULL DEFAULT 0,
    duration_secs INTEGER,
    modified_unix INTEGER NOT NULL DEFAULT 0,
    resume_secs INTEGER NOT NULL DEFAULT 0,
    play_count INTEGER NOT NULL DEFAULT 0,
    last_played_unix INTEGER,
    folder_path TEXT NOT NULL DEFAULT '',
    is_favorite INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_local_media_kind ON local_media_items(media_kind, title);
CREATE INDEX IF NOT EXISTS idx_local_media_folder ON local_media_items(folder_path);
CREATE INDEX IF NOT EXISTS idx_local_media_played ON local_media_items(last_played_unix DESC);

CREATE TABLE IF NOT EXISTS playback_sessions (
    id TEXT PRIMARY KEY,
    media_id TEXT NOT NULL,
    title TEXT NOT NULL,
    creator_id TEXT NOT NULL DEFAULT '',
    creator_name TEXT NOT NULL DEFAULT '',
    thumbnail_url TEXT,
    local_path TEXT,
    source_kind TEXT NOT NULL DEFAULT 'online-video',
    watched_secs INTEGER NOT NULL DEFAULT 0,
    played_at_unix INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_playback_sessions_time ON playback_sessions(played_at_unix DESC);
CREATE INDEX IF NOT EXISTS idx_playback_sessions_media ON playback_sessions(media_id);
"#;

pub(crate) fn configure_and_migrate(conn: &Connection) -> Result<(), StoreError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "mmap_size", 67_108_864_i64)?;
    conn.pragma_update(None, "cache_size", -16_000_i64)?;
    conn.pragma_update(None, "journal_size_limit", 16_777_216_i64)?;
    conn.pragma_update(None, "busy_timeout", 5_000)?;
    conn.set_prepared_statement_cache_capacity(64);

    conn.execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at_unix INTEGER NOT NULL
        )",
        [],
    )?;

    let current: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .optional()?
        .flatten()
        .unwrap_or(0);

    if current >= SCHEMA_VERSION {
        return Ok(());
    }

    if current < 1 {
        conn.execute_batch(MIGRATION_V1_SQL)?;
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_unix)
             VALUES (1, strftime('%s','now'))",
            [],
        )?;
    }

    if current < 2 {
        conn.execute_batch(MIGRATION_V2_SQL)?;
        ensure_history_v2_columns(conn)?;
        // Backfill multi-folder membership table from existing primary `folder_id` column.
        conn.execute(
            "INSERT OR IGNORE INTO subscription_folder_members (profile_id, channel_id, folder_id)
             SELECT profile_id, channel_id, folder_id
             FROM subscriptions
             WHERE folder_id IS NOT NULL",
            [],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_unix)
             VALUES (2, strftime('%s','now'))",
            [],
        )?;
    }

    if current < 3 {
        conn.execute_batch(MIGRATION_V3_SQL)?;
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_unix)
             VALUES (3, strftime('%s','now'))",
            [],
        )?;
    }

    if current < 4 {
        conn.execute_batch(MIGRATION_V4_SQL)?;
        ensure_profiles_v4_columns(conn)?;
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_unix)
             VALUES (4, strftime('%s','now'))",
            [],
        )?;
    }

    if current < 5 {
        ensure_subscriptions_v5_columns(conn)?;
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_unix)
             VALUES (5, strftime('%s','now'))",
            [],
        )?;
    }

    // Seed built-in immutable Online superset workspace, Local Media workspace, and protected playlists.
    conn.execute(
        "INSERT OR IGNORE INTO profiles (id, name, badge_color_hex, is_all_channels, workspace_kind, created_at_unix)
         VALUES (?1, 'All Channels', '#3B82F6', 1, 'online', strftime('%s','now'))",
        params![ALL_CHANNELS_PROFILE_ID],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO profiles (id, name, badge_color_hex, is_all_channels, workspace_kind, created_at_unix)
         VALUES (?1, 'Local Media', '#0D9488', 0, 'local-media', strftime('%s','now'))",
        params![LOCAL_MEDIA_PROFILE_ID],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO playlists (id, title, description, is_local, is_protected, updated_at_unix)
         VALUES (?1, 'Favorites', 'Protected local favorites playlist', 1, 1, strftime('%s','now'))",
        params![FAVORITES_PLAYLIST_ID],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO playlists (id, title, description, is_local, is_protected, updated_at_unix)
         VALUES (?1, 'Watch Later', 'Protected local watch later playlist', 1, 1, strftime('%s','now'))",
        params![WATCH_LATER_PLAYLIST_ID],
    )?;

    Ok(())
}

fn ensure_subscriptions_v5_columns(conn: &Connection) -> Result<(), StoreError> {
    if !table_has_column(conn, "subscriptions", "subscriber_count")? {
        conn.execute(
            "ALTER TABLE subscriptions ADD COLUMN subscriber_count INTEGER",
            [],
        )?;
    }
    Ok(())
}

fn ensure_profiles_v4_columns(conn: &Connection) -> Result<(), StoreError> {
    if !table_has_column(conn, "profiles", "workspace_kind")? {
        conn.execute(
            "ALTER TABLE profiles ADD COLUMN workspace_kind TEXT NOT NULL DEFAULT 'online'",
            [],
        )?;
    }
    Ok(())
}

fn ensure_history_v2_columns(conn: &Connection) -> Result<(), StoreError> {
    let additions = [
        ("published_unix", "INTEGER"),
        ("view_count", "INTEGER"),
        ("feed_kind", "TEXT NOT NULL DEFAULT 'videos'"),
        ("is_live", "INTEGER NOT NULL DEFAULT 0"),
        ("is_upcoming", "INTEGER NOT NULL DEFAULT 0"),
    ];
    for (col_name, col_type) in additions {
        if !table_has_column(conn, "history", col_name)? {
            let sql = format!("ALTER TABLE history ADD COLUMN {col_name} {col_type}");
            conn.execute(&sql, [])?;
        }
    }
    Ok(())
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, StoreError> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}
