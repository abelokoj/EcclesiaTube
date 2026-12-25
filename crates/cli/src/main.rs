//! Headless command-line companion binary (`ecclesiatube-cli`) for Ecclesia Tube.
//!
//! Provides scriptable access to local library inspection, subscription import/export, feed and
//! metadata queries, offline downloads, signed pack verification, deep-link parsing, v4 icon
//! listing, and system diagnostics with human-readable or `--json` output.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};
use ecclesia_tube_core::{
    AppIconStyle, ChannelId, DownloadStatus, EnrichmentSettings, FeedKind, MediaSource,
    PlayerEngineKind, ProfileId, SearchDateFilter, SearchDurationFilter, SearchFilters,
    SearchResultItem, SearchSortOrder, SearchTypeFilter, VideoId,
};
use ecclesia_tube_downloads::DownloadQueue;
use ecclesia_tube_enrich::EnrichmentHub;
use ecclesia_tube_extract::{
    ExtractionRouter, ExtractorConfig, RssFetchOutcome, fetch_channel_rss_xml, parse_atom_feed,
};
use ecclesia_tube_packs::{
    BinarySearchPolicy, PackManager, RuntimeBinary, inspect_zip_entries, parse_manifest_json,
    sha256_hex, verify_file_digest, verify_manifest_signature,
};
use ecclesia_tube_platform::{DeepLinkTarget, distinct_user_icon_filename, parse_deep_link};
use ecclesia_tube_player::{
    PlayerRouter, discover_installed_external_players, preset_display_name,
};
use ecclesia_tube_store::{ALL_CHANNELS_PROFILE_ID, ExchangeFormat, Store};
use ecclesia_tube_sync::{SyncConfig, SyncCoordinator};
use serde::Serialize;

/// Ecclesia Tube headless command-line companion.
#[derive(Debug, Parser)]
#[command(
    name = "ecclesiatube-cli",
    version,
    about = "Headless CLI companion for Ecclesia Tube"
)]
struct Cli {
    /// Emit structured JSON output instead of human-readable tables.
    #[arg(long, global = true)]
    json: bool,
    /// Optional SQLite library database path (defaults to an isolated in-memory store when omitted
    /// for diagnostics, or the platform user library database when present).
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    /// Subcommand to execute.
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Print workspace diagnostics, SQLite schema version, playback engine probes, and icon status.
    Doctor {
        /// Optional runtime packs directory to inspect.
        #[arg(long)]
        packs_dir: Option<PathBuf>,
    },
    /// List the 6 packaged v4 application icon variants (`RT_GROUP_ICON 1..=6`).
    Icons,
    /// Parse a media URL or `ecclesiatube://` deep link into its canonical route.
    ParseLink {
        /// Input URL or deep link.
        url: String,
    },
    /// Fetch video metadata (and optionally stream summaries) for a video ID or URL.
    Info {
        /// Video identifier or full video URL.
        target: String,
        /// Also resolve available adaptive/progressive/HLS stream counts.
        #[arg(long)]
        streams: bool,
    },
    /// Search videos, channels, and playlists with optional filters.
    Search {
        /// Search query text.
        query: String,
        /// Filter by item kind.
        #[arg(long, value_enum, default_value_t = CliSearchKind::All)]
        kind: CliSearchKind,
        /// Filter by duration bucket.
        #[arg(long, value_enum, default_value_t = CliSearchDuration::Any)]
        duration: CliSearchDuration,
        /// Filter by upload date window.
        #[arg(long, value_enum, default_value_t = CliSearchDate::Any)]
        date: CliSearchDate,
        /// Result ordering.
        #[arg(long, value_enum, default_value_t = CliSearchSort::Relevance)]
        sort: CliSearchSort,
        /// Maximum results to print.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show cached subscription feed items or fetch a live channel Atom/RSS feed.
    Feed {
        /// Workspace profile ID (`all-channels` by default).
        #[arg(long, default_value = ALL_CHANNELS_PROFILE_ID)]
        profile: String,
        /// Optional single channel ID (`UC...`) to fetch live RSS feed for.
        #[arg(long)]
        channel: Option<String>,
        /// Feed bucket (`videos`, `shorts`, `live`, `posts`).
        #[arg(long, value_enum, default_value_t = CliFeedKind::Videos)]
        kind: CliFeedKind,
        /// Maximum number of items to display.
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Manage local subscriptions (`list`, `import`, `export`).
    Subs {
        /// Subscription sub-action.
        #[command(subcommand)]
        action: SubsAction,
    },
    /// List local playlists stored in the SQLite library.
    Playlists,
    /// List or search local watch history entries.
    History {
        /// Optional full-text search query.
        #[arg(long)]
        query: Option<String>,
        /// Maximum entries to display.
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Pagination offset.
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// List persisted offline download records.
    Downloads {
        /// Optional status filter.
        #[arg(long, value_enum)]
        status: Option<CliDownloadStatus>,
    },
    /// Inspect installed signed runtime packs or cryptographically verify a pack archive.
    Packs {
        /// Pack sub-action.
        #[command(subcommand)]
        action: PacksAction,
    },
}

#[derive(Debug, Subcommand)]
enum SubsAction {
    /// List subscribed channels in a profile.
    List {
        /// Workspace profile ID (`all-channels` by default).
        #[arg(long, default_value = ALL_CHANNELS_PROFILE_ID)]
        profile: String,
    },
    /// Import subscriptions from OPML, Portable JSON, NDJSON, or Takeout CSV/JSON.
    Import {
        /// Input file path.
        path: PathBuf,
        /// Target workspace profile ID (`all-channels` by default).
        #[arg(long, default_value = ALL_CHANNELS_PROFILE_ID)]
        profile: String,
        /// Explicit format override (auto-detected from extension when omitted).
        #[arg(long, value_enum)]
        format: Option<CliExchangeFormat>,
    },
    /// Export subscriptions to OPML, Portable JSON, NDJSON, or Takeout CSV/JSON.
    Export {
        /// Destination output file path.
        path: PathBuf,
        /// Source workspace profile ID (`all-channels` by default).
        #[arg(long, default_value = ALL_CHANNELS_PROFILE_ID)]
        profile: String,
        /// Explicit format override (auto-detected from extension when omitted).
        #[arg(long, value_enum)]
        format: Option<CliExchangeFormat>,
    },
}

#[derive(Debug, Subcommand)]
enum PacksAction {
    /// Report installed runtime packs and discovered host/pack binaries (`libmpv`, `yt-dlp`, `ffmpeg`, `bgutil-pot`).
    Status {
        /// Optional runtime packs directory override.
        #[arg(long)]
        packs_dir: Option<PathBuf>,
    },
    /// Verify a signed pack manifest (Ed25519 against compiled-in maintainer key), archive SHA-256, and ZIP traversal safety.
    Verify {
        /// Path to the signed `manifest.json` file.
        manifest: PathBuf,
        /// Path to the downloaded `.zip` pack archive.
        archive: PathBuf,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSearchKind {
    All,
    Video,
    Shorts,
    Channel,
    Playlist,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSearchDuration {
    Any,
    Short,
    Medium,
    Long,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSearchDate {
    Any,
    LastHour,
    Today,
    ThisWeek,
    ThisMonth,
    ThisYear,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSearchSort {
    Relevance,
    UploadDate,
    ViewCount,
    Rating,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliFeedKind {
    Videos,
    Shorts,
    Live,
    Posts,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliDownloadStatus {
    Queued,
    Downloading,
    Muxing,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExchangeFormat {
    PortableJson,
    Ndjson,
    Opml,
    TakeoutCsv,
    TakeoutJson,
}

#[derive(Debug, Serialize)]
struct DoctorOutput {
    version: String,
    version_digest: String,
    sqlite_schema_version: i64,
    profiles_count: usize,
    app_icons_embedded: usize,
    preferred_engine: PlayerEngineKind,
    active_engine: PlayerEngineKind,
    libmpv_available: bool,
    libmpv_path: Option<String>,
    fallback_reason: Option<String>,
    external_players: Vec<ExternalPlayerEntry>,
    downloads_queued: usize,
    sponsorblock_enabled: bool,
    prefer_rss_feeds: bool,
    sync_transport: String,
    installed_packs: usize,
    windows_dxgi_composition_ready: bool,
}

#[derive(Debug, Serialize)]
struct ExternalPlayerEntry {
    name: String,
    path: String,
}

#[derive(Debug, Serialize)]
struct IconEntry {
    resource_id: u16,
    slot_id: String,
    file_stem: String,
    label: String,
    short_label: String,
    distinct_user_ico: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "route", rename_all = "kebab-case")]
enum ParsedLinkOutput {
    Watch {
        video_id: String,
        start_secs: Option<u64>,
    },
    Channel {
        channel_id: String,
    },
    ChannelHandle {
        handle: String,
    },
    Playlist {
        playlist_id: String,
    },
    Search {
        query: String,
    },
    LocalFile {
        path: String,
    },
    ExternalMediaUrl {
        url: String,
    },
}

#[derive(Debug, Serialize)]
struct PackBinaryStatus {
    name: String,
    found: bool,
    path: Option<String>,
    origin: Option<String>,
}

#[derive(Debug, Serialize)]
struct PacksStatusOutput {
    packs_root: String,
    installed_packs: Vec<ecclesia_tube_packs::InstalledPackReceipt>,
    binaries: Vec<PackBinaryStatus>,
}

#[derive(Debug, Serialize)]
struct PackVerifyOutput {
    pack_id: String,
    version: String,
    target: String,
    signature_valid: bool,
    digest_valid: bool,
    archive_bytes: u64,
    zip_entries_count: usize,
}

#[derive(Debug, Serialize)]
struct VideoInfoOutput {
    details: ecclesia_tube_core::VideoDetails,
    video_streams_count: Option<usize>,
    audio_streams_count: Option<usize>,
    captions_count: Option<usize>,
    has_hls: Option<bool>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match execute(cli) {
        Ok(output) => {
            if !output.is_empty() {
                println!("{output}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<String, String> {
    let json = cli.json;
    let db_path = cli.db;

    match cli.command {
        Commands::Doctor { packs_dir } => cmd_doctor(db_path.as_deref(), packs_dir, json),
        Commands::Icons => cmd_icons(json),
        Commands::ParseLink { url } => cmd_parse_link(&url, json),
        Commands::Info { target, streams } => cmd_info(&target, streams, json),
        Commands::Search {
            query,
            kind,
            duration,
            date,
            sort,
            limit,
        } => cmd_search(&query, kind, duration, date, sort, limit, json),
        Commands::Feed {
            profile,
            channel,
            kind,
            limit,
        } => cmd_feed(
            db_path.as_deref(),
            &profile,
            channel.as_deref(),
            kind,
            limit,
            json,
        ),
        Commands::Subs { action } => cmd_subs(db_path.as_deref(), action, json),
        Commands::Playlists => cmd_playlists(db_path.as_deref(), json),
        Commands::History {
            query,
            limit,
            offset,
        } => cmd_history(db_path.as_deref(), query.as_deref(), limit, offset, json),
        Commands::Downloads { status } => cmd_downloads(db_path.as_deref(), status, json),
        Commands::Packs { action } => cmd_packs(action, json),
    }
}

fn open_store(db: Option<&Path>) -> Result<Store, String> {
    match db {
        Some(path) => Store::open(path).map_err(|e| e.to_string()),
        None => Store::open_in_memory().map_err(|e| e.to_string()),
    }
}

fn format_json<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|e| e.to_string())
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn cmd_doctor(db: Option<&Path>, packs_dir: Option<PathBuf>, json: bool) -> Result<String, String> {
    let store = open_store(db)?;
    let version = store.schema_version().map_err(|e| e.to_string())?;
    let profiles = store.list_profiles().map_err(|e| e.to_string())?;
    let queue = DownloadQueue::new();
    let enrich = EnrichmentHub::new(EnrichmentSettings::default());
    let extract_cfg = ExtractorConfig::default();
    let sync = SyncCoordinator::new(SyncConfig::default());
    let packs_root = packs_dir.unwrap_or_else(PackManager::default_packs_dir);
    let pack_mgr = PackManager::new(packs_root.clone());
    let installed_packs = pack_mgr.list_installed().map(|v| v.len()).unwrap_or(0);
    let engine_status =
        PlayerRouter::probe_status(PlayerEngineKind::Libmpv, None, Some(&packs_root));
    let external_players: Vec<ExternalPlayerEntry> = discover_installed_external_players()
        .into_iter()
        .map(|(preset, path)| ExternalPlayerEntry {
            name: preset_display_name(preset).to_owned(),
            path: path.display().to_string(),
        })
        .collect();

    #[cfg(target_os = "windows")]
    let dxgi_ready = ecclesia_tube_player_win::VideoSurfaceHost::probe_dxgi_available();
    #[cfg(not(target_os = "windows"))]
    let dxgi_ready = false;

    let digest = sha256_hex(env!("CARGO_PKG_VERSION").as_bytes());
    let short_digest = digest.get(..8).unwrap_or(&digest).to_owned();

    let report = DoctorOutput {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        version_digest: short_digest,
        sqlite_schema_version: version,
        profiles_count: profiles.len(),
        app_icons_embedded: AppIconStyle::ALL.len(),
        preferred_engine: engine_status.preferred,
        active_engine: engine_status.active,
        libmpv_available: engine_status.libmpv_available,
        libmpv_path: engine_status
            .libmpv_path
            .as_ref()
            .map(|p| p.display().to_string()),
        fallback_reason: engine_status.fallback_reason,
        external_players,
        downloads_queued: queue.jobs().len(),
        sponsorblock_enabled: enrich.settings().sponsorblock_enabled,
        prefer_rss_feeds: extract_cfg.prefer_rss_for_feeds,
        sync_transport: format!("{:?}", sync.status().transport),
        installed_packs,
        windows_dxgi_composition_ready: dxgi_ready,
    };

    if json {
        return format_json(&report);
    }

    let mut lines = vec![
        format!(
            "ecclesiatube-cli {} ({})",
            report.version, report.version_digest
        ),
        format!("sqlite schema version: {}", report.sqlite_schema_version),
        format!("profiles configured: {}", report.profiles_count),
        format!("app icons embedded: {}", report.app_icons_embedded),
        format!(
            "playback engine: {:?} (libmpv available: {}, path: {})",
            report.active_engine,
            report.libmpv_available,
            report.libmpv_path.as_deref().unwrap_or("not installed")
        ),
        format!(
            "external players detected: {}",
            report.external_players.len()
        ),
        format!("installed runtime packs: {}", report.installed_packs),
        format!("downloads queued: {}", report.downloads_queued),
        format!("sponsorblock enabled: {}", report.sponsorblock_enabled),
        format!("prefer rss feeds: {}", report.prefer_rss_feeds),
        format!("sync transport: {}", report.sync_transport),
    ];
    if let Some(ref reason) = report.fallback_reason {
        lines.push(format!("engine note: {reason}"));
    }
    #[cfg(target_os = "windows")]
    lines.push(format!(
        "windows dxgi composition ready: {}",
        report.windows_dxgi_composition_ready
    ));
    Ok(lines.join("\n"))
}

fn cmd_icons(json: bool) -> Result<String, String> {
    let entries: Vec<IconEntry> = AppIconStyle::ALL
        .iter()
        .map(|&icon| IconEntry {
            resource_id: icon.resource_id(),
            slot_id: icon.id().to_owned(),
            file_stem: icon.file_stem().to_owned(),
            label: icon.label().to_owned(),
            short_label: icon.short_label().to_owned(),
            distinct_user_ico: distinct_user_icon_filename(icon),
        })
        .collect();

    if json {
        return format_json(&entries);
    }

    let lines: Vec<String> = entries
        .iter()
        .map(|e| {
            format!(
                "RT_GROUP_ICON {:>2} | {} | {} ({})",
                e.resource_id, e.file_stem, e.label, e.distinct_user_ico
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

fn cmd_parse_link(url: &str, json: bool) -> Result<String, String> {
    let target = parse_deep_link(url).map_err(|e| e.to_string())?;
    let out = match &target {
        DeepLinkTarget::Watch {
            video_id,
            start_secs,
        } => ParsedLinkOutput::Watch {
            video_id: video_id.as_str().to_owned(),
            start_secs: *start_secs,
        },
        DeepLinkTarget::Channel(id) => ParsedLinkOutput::Channel {
            channel_id: id.as_str().to_owned(),
        },
        DeepLinkTarget::ChannelHandle(handle) => ParsedLinkOutput::ChannelHandle {
            handle: handle.clone(),
        },
        DeepLinkTarget::Playlist(id) => ParsedLinkOutput::Playlist {
            playlist_id: id.as_str().to_owned(),
        },
        DeepLinkTarget::Search(query) => ParsedLinkOutput::Search {
            query: query.clone(),
        },
        DeepLinkTarget::LocalFile(path) => ParsedLinkOutput::LocalFile {
            path: path.display().to_string(),
        },
        DeepLinkTarget::ExternalMediaUrl(url) => {
            ParsedLinkOutput::ExternalMediaUrl { url: url.clone() }
        }
    };
    if json {
        return format_json(&out);
    }
    Ok(format!("{target:?}"))
}

fn resolve_video_id_input(raw: &str) -> Result<VideoId, String> {
    if let Ok(DeepLinkTarget::Watch { video_id, .. }) = parse_deep_link(raw) {
        return Ok(video_id);
    }
    VideoId::try_new(raw).map_err(|e| format!("invalid video ID or URL `{raw}`: {e}"))
}

fn cmd_info(target: &str, include_streams: bool, json: bool) -> Result<String, String> {
    let video_id = resolve_video_id_input(target)?;
    let router = ExtractionRouter::new(ExtractorConfig::default(), None)
        .map_err(|e| format!("failed to initialize extractor: {e}"))?;
    let details = router
        .fetch_video_details(&video_id)
        .map_err(|e| e.to_string())?;

    let stream_counts = if include_streams {
        let manifest = router
            .resolve_streams(&video_id)
            .map_err(|e| e.to_string())?;
        Some((
            manifest.video_streams.len(),
            manifest.audio_streams.len(),
            manifest.captions.len(),
            manifest.hls_manifest_url.is_some(),
        ))
    } else {
        None
    };

    let output = VideoInfoOutput {
        details,
        video_streams_count: stream_counts.map(|c| c.0),
        audio_streams_count: stream_counts.map(|c| c.1),
        captions_count: stream_counts.map(|c| c.2),
        has_hls: stream_counts.map(|c| c.3),
    };

    if json {
        return format_json(&output);
    }

    let mut lines = vec![
        format!("id: {}", output.details.summary.id),
        format!("title: {}", output.details.summary.title),
        format!(
            "channel: {} ({})",
            output.details.summary.channel_name, output.details.summary.channel_id
        ),
        format!(
            "duration_secs: {}",
            output
                .details
                .summary
                .duration_secs
                .map_or_else(|| "live/unknown".to_owned(), |d| d.to_string())
        ),
        format!("chapters: {}", output.details.chapters.len()),
        format!("playability: {:?}", output.details.playability),
    ];
    if let Some((v, a, c, hls)) = stream_counts {
        lines.push(format!(
            "streams: {v} video, {a} audio, {c} captions, hls={hls}"
        ));
    }
    Ok(lines.join("\n"))
}

fn cmd_search(
    query: &str,
    kind: CliSearchKind,
    duration: CliSearchDuration,
    date: CliSearchDate,
    sort: CliSearchSort,
    limit: usize,
    json: bool,
) -> Result<String, String> {
    let filters = SearchFilters {
        kind: match kind {
            CliSearchKind::All => SearchTypeFilter::All,
            CliSearchKind::Video => SearchTypeFilter::Video,
            CliSearchKind::Shorts => SearchTypeFilter::Shorts,
            CliSearchKind::Channel => SearchTypeFilter::Channel,
            CliSearchKind::Playlist => SearchTypeFilter::Playlist,
        },
        duration: match duration {
            CliSearchDuration::Any => SearchDurationFilter::Any,
            CliSearchDuration::Short => SearchDurationFilter::Short,
            CliSearchDuration::Medium => SearchDurationFilter::Medium,
            CliSearchDuration::Long => SearchDurationFilter::Long,
        },
        date: match date {
            CliSearchDate::Any => SearchDateFilter::Any,
            CliSearchDate::LastHour => SearchDateFilter::LastHour,
            CliSearchDate::Today => SearchDateFilter::Today,
            CliSearchDate::ThisWeek => SearchDateFilter::ThisWeek,
            CliSearchDate::ThisMonth => SearchDateFilter::ThisMonth,
            CliSearchDate::ThisYear => SearchDateFilter::ThisYear,
        },
        sort: match sort {
            CliSearchSort::Relevance => SearchSortOrder::Relevance,
            CliSearchSort::UploadDate => SearchSortOrder::UploadDate,
            CliSearchSort::ViewCount => SearchSortOrder::ViewCount,
            CliSearchSort::Rating => SearchSortOrder::Rating,
        },
        features: Vec::new(),
        family_safe_only: false,
    };

    let router = ExtractionRouter::new(ExtractorConfig::default(), None)
        .map_err(|e| format!("failed to initialize extractor: {e}"))?;
    let mut results = router
        .search(query, &filters, None)
        .map_err(|e| e.to_string())?;
    results.items.truncate(limit);

    if json {
        return format_json(&results);
    }

    if results.items.is_empty() {
        return Ok(format!("no results for `{query}`"));
    }

    let lines: Vec<String> = results
        .items
        .iter()
        .map(|item| match item {
            SearchResultItem::Video(v) => {
                format!("[video] {} | {} | {}", v.id, v.channel_name, v.title)
            }
            SearchResultItem::Channel(c) => format!("[channel] {} | {}", c.id, c.name),
            SearchResultItem::Playlist(p) => {
                format!("[playlist] {} | {} ({} items)", p.id, p.title, p.item_count)
            }
        })
        .collect();
    Ok(lines.join("\n"))
}

fn map_feed_kind(kind: CliFeedKind) -> FeedKind {
    match kind {
        CliFeedKind::Videos => FeedKind::Videos,
        CliFeedKind::Shorts => FeedKind::Shorts,
        CliFeedKind::Live => FeedKind::Live,
        CliFeedKind::Posts => FeedKind::Posts,
    }
}

fn cmd_feed(
    db: Option<&Path>,
    profile: &str,
    channel: Option<&str>,
    kind: CliFeedKind,
    limit: usize,
    json: bool,
) -> Result<String, String> {
    let feed_kind = map_feed_kind(kind);

    let items = if let Some(ch_raw) = channel {
        let ch_id = ChannelId::try_new(ch_raw).map_err(|e| e.to_string())?;
        match fetch_channel_rss_xml(&ch_id, None).map_err(|e| e.to_string())? {
            RssFetchOutcome::NotModified => Vec::new(),
            RssFetchOutcome::Updated { xml, .. } => {
                let mut parsed = parse_atom_feed(&ch_id, ch_id.as_str(), feed_kind, &xml)
                    .map_err(|e| e.to_string())?;
                parsed.truncate(limit);
                parsed
            }
        }
    } else {
        let store = open_store(db)?;
        let profile_id = ProfileId::try_new(profile).map_err(|e| e.to_string())?;
        let subs = store
            .list_subscriptions(&profile_id)
            .map_err(|e| e.to_string())?;
        let channel_ids: Vec<ChannelId> = subs.into_iter().map(|s| s.channel_id).collect();
        store
            .list_cached_feed(&channel_ids, feed_kind, limit, 0)
            .map_err(|e| e.to_string())?
    };

    if json {
        return format_json(&items);
    }

    if items.is_empty() {
        return Ok("no feed items found".to_owned());
    }

    let lines: Vec<String> = items
        .iter()
        .map(|it| {
            format!(
                "{} | {} | {}",
                it.video.id, it.video.channel_name, it.video.title
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

fn detect_exchange_format(path: &Path, explicit: Option<CliExchangeFormat>) -> ExchangeFormat {
    if let Some(fmt) = explicit {
        return match fmt {
            CliExchangeFormat::PortableJson => ExchangeFormat::PortableJson,
            CliExchangeFormat::Ndjson => ExchangeFormat::NdjsonDb,
            CliExchangeFormat::Opml => ExchangeFormat::Opml,
            CliExchangeFormat::TakeoutCsv => ExchangeFormat::TakeoutCsv,
            CliExchangeFormat::TakeoutJson => ExchangeFormat::TakeoutJson,
        };
    }

    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("opml" | "xml") => ExchangeFormat::Opml,
        Some("csv") => ExchangeFormat::TakeoutCsv,
        Some("ndjson" | "db") => ExchangeFormat::NdjsonDb,
        _ => ExchangeFormat::PortableJson,
    }
}

fn cmd_subs(db: Option<&Path>, action: SubsAction, json: bool) -> Result<String, String> {
    let store = open_store(db)?;
    match action {
        SubsAction::List { profile } => {
            let profile_id = ProfileId::try_new(&profile).map_err(|e| e.to_string())?;
            let subs = store
                .list_subscriptions(&profile_id)
                .map_err(|e| e.to_string())?;
            if json {
                return format_json(&subs);
            }
            if subs.is_empty() {
                return Ok(format!("no subscriptions in profile `{profile}`"));
            }
            let lines: Vec<String> = subs
                .iter()
                .map(|s| format!("{} | {}", s.channel_id, s.channel_name))
                .collect();
            Ok(lines.join("\n"))
        }
        SubsAction::Import {
            path,
            profile,
            format,
        } => {
            let profile_id = ProfileId::try_new(&profile).map_err(|e| e.to_string())?;
            let payload = fs::read_to_string(&path)
                .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
            let fmt = detect_exchange_format(&path, format);
            let report = store
                .import_subscriptions(&profile_id, fmt, &payload, now_unix_secs())
                .map_err(|e| e.to_string())?;
            if json {
                return format_json(&report);
            }
            Ok(format!(
                "imported {} subscription(s), {} folder(s) into `{profile}` (skipped: {})",
                report.subscriptions_imported, report.folders_imported, report.skipped_records
            ))
        }
        SubsAction::Export {
            path,
            profile,
            format,
        } => {
            let profile_id = ProfileId::try_new(&profile).map_err(|e| e.to_string())?;
            let fmt = detect_exchange_format(&path, format);
            let data = store
                .export_subscriptions(&profile_id, fmt)
                .map_err(|e| e.to_string())?;
            fs::write(&path, &data)
                .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
            if json {
                return format_json(&serde_json::json!({
                    "exported_path": path.display().to_string(),
                    "profile": profile,
                    "format": fmt,
                    "bytes_written": data.len(),
                }));
            }
            Ok(format!(
                "exported subscriptions from `{profile}` to {} ({} bytes)",
                path.display(),
                data.len()
            ))
        }
    }
}

fn cmd_playlists(db: Option<&Path>, json: bool) -> Result<String, String> {
    let store = open_store(db)?;
    let playlists = store.list_playlists().map_err(|e| e.to_string())?;
    if json {
        return format_json(&playlists);
    }
    if playlists.is_empty() {
        return Ok("no playlists found".to_owned());
    }
    let lines: Vec<String> = playlists
        .iter()
        .map(|p| {
            let tag = if p.is_protected { " [protected]" } else { "" };
            format!("{} | {} ({} items){tag}", p.id, p.title, p.item_count)
        })
        .collect();
    Ok(lines.join("\n"))
}

fn cmd_history(
    db: Option<&Path>,
    query: Option<&str>,
    limit: usize,
    offset: usize,
    json: bool,
) -> Result<String, String> {
    let store = open_store(db)?;
    let entries = store
        .list_history(query, limit, offset)
        .map_err(|e| e.to_string())?;
    if json {
        return format_json(&entries);
    }
    if entries.is_empty() {
        return Ok("no watch history entries found".to_owned());
    }
    let lines: Vec<String> = entries
        .iter()
        .map(|h| {
            format!(
                "{} | {}s | {} | {}",
                h.video.id, h.progress_secs, h.video.channel_name, h.video.title
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

fn cmd_downloads(
    db: Option<&Path>,
    status: Option<CliDownloadStatus>,
    json: bool,
) -> Result<String, String> {
    let store = open_store(db)?;
    let filter = status.map(|s| match s {
        CliDownloadStatus::Queued => DownloadStatus::Queued,
        CliDownloadStatus::Downloading => DownloadStatus::Downloading,
        CliDownloadStatus::Muxing => DownloadStatus::Muxing,
        CliDownloadStatus::Paused => DownloadStatus::Paused,
        CliDownloadStatus::Completed => DownloadStatus::Completed,
        CliDownloadStatus::Failed => DownloadStatus::Failed,
        CliDownloadStatus::Cancelled => DownloadStatus::Cancelled,
    });
    let records = store.list_downloads(filter).map_err(|e| e.to_string())?;
    if json {
        return format_json(&records);
    }
    if records.is_empty() {
        return Ok("no downloads found".to_owned());
    }
    let lines: Vec<String> = records
        .iter()
        .map(|d| {
            format!(
                "{} | {:?} | {:?} | {} ({} bytes)",
                d.id, d.status, d.quality, d.title, d.bytes_downloaded
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

fn cmd_packs(action: PacksAction, json: bool) -> Result<String, String> {
    match action {
        PacksAction::Status { packs_dir } => {
            let root = packs_dir.unwrap_or_else(PackManager::default_packs_dir);
            let manager = PackManager::new(root.clone());
            let installed = manager.list_installed().map_err(|e| e.to_string())?;
            let binaries: Vec<PackBinaryStatus> = RuntimeBinary::ALL
                .iter()
                .map(|&bin| {
                    let discovered =
                        manager.discover_binary(bin, BinarySearchPolicy::PackFirstThenSystem);
                    PackBinaryStatus {
                        name: bin.canonical_name().to_owned(),
                        found: discovered.is_some(),
                        path: discovered.as_ref().map(|d| d.path.display().to_string()),
                        origin: discovered.as_ref().map(|d| format!("{:?}", d.origin)),
                    }
                })
                .collect();

            let status = PacksStatusOutput {
                packs_root: root.display().to_string(),
                installed_packs: installed,
                binaries,
            };
            if json {
                return format_json(&status);
            }

            let mut lines = vec![
                format!("packs root: {}", status.packs_root),
                format!("installed signed packs: {}", status.installed_packs.len()),
            ];
            for pack in &status.installed_packs {
                lines.push(format!(
                    "  - {} v{} ({:?}, {})",
                    pack.id, pack.version, pack.kind, pack.target
                ));
            }
            lines.push("runtime binaries:".to_owned());
            for bin in &status.binaries {
                if let Some(ref path) = bin.path {
                    lines.push(format!(
                        "  - {}: {} ({})",
                        bin.name,
                        path,
                        bin.origin.as_deref().unwrap_or("unknown")
                    ));
                } else {
                    lines.push(format!("  - {}: not installed", bin.name));
                }
            }
            Ok(lines.join("\n"))
        }
        PacksAction::Verify { manifest, archive } => {
            let manifest_raw = fs::read_to_string(&manifest)
                .map_err(|e| format!("failed to read {}: {e}", manifest.display()))?;
            let parsed = parse_manifest_json(&manifest_raw).map_err(|e| e.to_string())?;
            verify_manifest_signature(&parsed).map_err(|e| e.to_string())?;
            let archive_bytes_len =
                verify_file_digest(&archive, &parsed.sha256_hex, Some(parsed.size_bytes))
                    .map_err(|e| e.to_string())?;
            let archive_bytes = fs::read(&archive)
                .map_err(|e| format!("failed to read {}: {e}", archive.display()))?;
            let entries = inspect_zip_entries(&archive_bytes).map_err(|e| e.to_string())?;

            let out = PackVerifyOutput {
                pack_id: parsed.id.as_str().to_owned(),
                version: parsed.version,
                target: parsed.target,
                signature_valid: true,
                digest_valid: true,
                archive_bytes: archive_bytes_len,
                zip_entries_count: entries.len(),
            };
            if json {
                return format_json(&out);
            }
            Ok(format!(
                "VERIFIED pack {} v{} ({}, {} bytes, {} archive entries)",
                out.pack_id, out.version, out.target, out.archive_bytes, out.zip_entries_count
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn cli_doctor_icons_and_parse_link_emit_valid_json() {
        let doc = execute(Cli::parse_from(["ecclesiatube-cli", "--json", "doctor"]))
            .expect("doctor json");
        let parsed: serde_json::Value = serde_json::from_str(&doc).expect("valid doctor json");
        assert_eq!(parsed["app_icons_embedded"], 6);
        assert!(parsed["libmpv_available"].is_boolean());

        let icons =
            execute(Cli::parse_from(["ecclesiatube-cli", "--json", "icons"])).expect("icons json");
        let icons_val: serde_json::Value = serde_json::from_str(&icons).expect("valid icons json");
        assert_eq!(icons_val.as_array().map(Vec::len), Some(6));

        let link = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--json",
            "parse-link",
            "https://www.youtube.com/@RustLang_Official/videos",
        ]))
        .expect("parse-link json");
        let link_val: serde_json::Value = serde_json::from_str(&link).expect("valid link json");
        assert_eq!(link_val["route"], "channel-handle");
        assert_eq!(link_val["handle"], "@RustLang_Official");
    }

    #[test]
    fn cli_subs_import_export_list_playlists_history_downloads_and_packs_work_end_to_end() {
        let dir = TempDir::new().expect("tempdir");
        let db = dir.path().join("library.db");
        let opml_in = dir.path().join("subs.opml");
        let json_out = dir.path().join("subs-out.json");
        let packs_dir = dir.path().join("packs");

        fs::write(
            &opml_in,
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <opml version="1.1">
              <body>
                <outline text="Subscriptions" title="Subscriptions">
                  <outline type="rss" text="Rust Systems" title="Rust Systems" xmlUrl="https://www.youtube.com/feeds/videos.xml?channel_id=UC_rust_systems_01"/>
                </outline>
              </body>
            </opml>"#,
        )
        .expect("write opml");

        let imp = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--db",
            db.to_str().expect("utf8 db"),
            "--json",
            "subs",
            "import",
            opml_in.to_str().expect("utf8 opml"),
        ]))
        .expect("subs import");
        let imp_val: serde_json::Value = serde_json::from_str(&imp).expect("import json");
        assert_eq!(imp_val["subscriptions_imported"], 1);

        let list = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--db",
            db.to_str().expect("utf8 db"),
            "--json",
            "subs",
            "list",
        ]))
        .expect("subs list");
        assert!(list.contains("UC_rust_systems_01"));

        let exp = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--db",
            db.to_str().expect("utf8 db"),
            "--json",
            "subs",
            "export",
            json_out.to_str().expect("utf8 json out"),
        ]))
        .expect("subs export");
        assert!(exp.contains("bytes_written"));
        assert!(json_out.is_file());

        let pl = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--db",
            db.to_str().expect("utf8 db"),
            "--json",
            "playlists",
        ]))
        .expect("playlists");
        assert!(serde_json::from_str::<serde_json::Value>(&pl).is_ok());

        let hist = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--db",
            db.to_str().expect("utf8 db"),
            "--json",
            "history",
        ]))
        .expect("history");
        assert!(serde_json::from_str::<serde_json::Value>(&hist).is_ok());

        let dl = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--db",
            db.to_str().expect("utf8 db"),
            "--json",
            "downloads",
        ]))
        .expect("downloads");
        assert!(serde_json::from_str::<serde_json::Value>(&dl).is_ok());

        let packs = execute(Cli::parse_from([
            "ecclesiatube-cli",
            "--json",
            "packs",
            "status",
            "--packs-dir",
            packs_dir.to_str().expect("utf8 packs"),
        ]))
        .expect("packs status");
        let packs_val: serde_json::Value = serde_json::from_str(&packs).expect("packs json");
        assert_eq!(packs_val["binaries"].as_array().map(Vec::len), Some(4));
    }
}
