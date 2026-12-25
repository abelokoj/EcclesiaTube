//! Extended YouTube InnerTube parsers for Live Chat / VOD Replay, Most-Replayed Heatmaps,
//! Channel Community Posts, Hashtag feeds, and Channel Extended Tabs (`Releases`, `Podcasts`,
//! `About`).

use std::time::{SystemTime, UNIX_EPOCH};

use ecclesia_tube_core::{
    ChannelId, CommunityPost, FeedItem, FeedKind, HeatmapBucket, LiveChatEntry, MediaError,
    PlaylistEntry, PlaylistId, PlaylistSummary, VideoId, VideoSummary,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::rustypipe_client::normalize_thumbnail_url;

/// Distinguishes live broadcast chat from archived VOD live-chat replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveChatMode {
    /// Active live broadcast chat (`/youtubei/v1/live_chat/get_live_chat`).
    #[default]
    Live,
    /// Archived VOD chat replay (`/youtubei/v1/live_chat/get_live_chat_replay`).
    Replay,
}

/// Paginated response returned by Live Chat / VOD Replay extraction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveChatPage {
    /// Extracted chat entries in chronological order.
    pub entries: Vec<LiveChatEntry>,
    /// Next continuation token for polling or loading subsequent replay windows.
    pub continuation: Option<String>,
    /// Whether this stream is an active live chat or an archived VOD replay.
    pub mode: LiveChatMode,
}

/// External website or social link listed on a channel's About panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelExternalLink {
    /// Display title (for example `"Website"` or `"GitHub"`).
    pub title: String,
    /// Canonical destination URL.
    pub url: String,
}

/// Extended About metadata for a channel (joined date, country, views, counts, and links).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAboutDetails {
    /// Channel identifier.
    pub channel_id: ChannelId,
    /// Full channel description.
    pub description: String,
    /// Creation / joined date label (for example `"2014-05-12"` or `"Joined May 12, 2014"`).
    pub joined_date: Option<String>,
    /// Channel country code or name, if published.
    pub country: Option<String>,
    /// Cumulative channel video views, if published.
    pub total_views: Option<u64>,
    /// Total published video count, if available.
    pub video_count: Option<u64>,
    /// Subscriber count, if public.
    pub subscriber_count: Option<u64>,
    /// External links published in the channel's About panel.
    pub links: Vec<ChannelExternalLink>,
}

/// Extended channel playlist-style tab selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelExtendedTab {
    /// Official album / single releases tab (`Releases`).
    Releases,
    /// Channel podcasts tab (`Podcasts`).
    Podcasts,
}

/// One paginated page of channel uploads (`Videos`, `Shorts`, or `Live`) plus optional next token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelVideosPage {
    /// Extracted channel feed items in display order.
    pub items: Vec<FeedItem>,
    /// Optional InnerTube continuation token for fetching subsequent pages.
    pub continuation: Option<String>,
}

/// One paginated page of channel playlists, releases, or podcasts plus optional next token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelPlaylistsPage {
    /// Extracted playlist collections in display order.
    pub items: Vec<PlaylistSummary>,
    /// Optional InnerTube continuation token for fetching subsequent pages.
    pub continuation: Option<String>,
}

/// One paginated page of channel community posts plus optional next token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelPostsPage {
    /// Extracted community posts in display order.
    pub items: Vec<CommunityPost>,
    /// Optional InnerTube continuation token for fetching subsequent pages.
    pub continuation: Option<String>,
}

/// Combined featured content extracted from a channel's `Home` tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelHomeData {
    /// Featured videos and shorts across shelves on the channel Home tab.
    pub videos: Vec<VideoSummary>,
    /// Featured playlists and collections surfaced on the channel Home tab.
    pub playlists: Vec<PlaylistSummary>,
}

/// One paginated page of a remote public playlist (`VL<playlistId>`) plus header summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePlaylistPage {
    /// Resolved playlist header summary (title, description, total video count).
    pub summary: PlaylistSummary,
    /// Ordered playlist video entries extracted from this page.
    pub entries: Vec<PlaylistEntry>,
    /// Optional InnerTube continuation token for fetching subsequent entries.
    pub continuation: Option<String>,
}

/// Regional discovery category queried by the Explore view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExploreCategory {
    /// Blended discovery feed across all five regional destination hubs.
    #[default]
    All,
    /// Regional Music destination hub.
    Music,
    /// Regional Gaming destination hub.
    Gaming,
    /// Regional News destination hub.
    News,
    /// Regional Sports destination hub.
    Sports,
    /// Regional Education and Learning destination hub.
    Education,
}

impl ExploreCategory {
    /// All Explore categories in UI tab display order.
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Music,
        Self::Gaming,
        Self::News,
        Self::Sports,
        Self::Education,
    ];

    /// Human-readable category label displayed on filter chips.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Music => "Music",
            Self::Gaming => "Gaming",
            Self::News => "News",
            Self::Sports => "Sports",
            Self::Education => "Education",
        }
    }

    /// Official regional InnerTube destination `browseId` values that back this category.
    #[must_use]
    pub const fn destination_browse_ids(self) -> &'static [&'static str] {
        match self {
            Self::All => &[
                "UCYfdidRxbB8Qhf0Nx7ioOYw",
                "UCtFRv9O2AHqOZjjynzrv-xg",
                "UCEgdi0XIXXZ-qJOFPf4JSKw",
                "UC-9-kyTW8ZkZNDHQJ6FgpwQ",
                "UCOpNcN46UbXVtpKMrmU4Abg",
            ],
            Self::Music => &["UC-9-kyTW8ZkZNDHQJ6FgpwQ"],
            Self::Gaming => &["UCOpNcN46UbXVtpKMrmU4Abg"],
            Self::News => &["UCYfdidRxbB8Qhf0Nx7ioOYw"],
            Self::Sports => &["UCEgdi0XIXXZ-qJOFPf4JSKw"],
            Self::Education => &["UCtFRv9O2AHqOZjjynzrv-xg"],
        }
    }

    /// Fallback search query used only if every regional destination hub is unreachable.
    #[must_use]
    pub const fn fallback_search_query(self) -> &'static str {
        match self {
            Self::All => "popular today",
            Self::Music => "official music video",
            Self::Gaming => "gaming gameplay",
            Self::News => "world news today",
            Self::Sports => "sports highlights",
            Self::Education => "science engineering lecture",
        }
    }
}

/// Combines multiple regional discovery lists into one deduplicated Explore feed.
///
/// When `popular` is `false`, items are interleaved round-robin across hubs for balanced
/// cross-category variety. When `popular` is `true`, items are sorted by descending view count.
#[must_use]
pub fn interleave_explore_videos(
    lists: Vec<Vec<VideoSummary>>,
    popular: bool,
) -> Vec<VideoSummary> {
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::new();
    let mut iters: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    loop {
        let mut progressed = false;
        for iter in &mut iters {
            if let Some(video) = iter.next() {
                progressed = true;
                if seen.insert(video.id.as_str().to_owned()) {
                    merged.push(video);
                }
            }
        }
        if !progressed {
            break;
        }
    }
    if popular {
        merged.sort_by_key(|a| std::cmp::Reverse(a.view_count.unwrap_or(0)));
    }
    merged.truncate(72);
    merged
}

/// Extracts the initial live chat (or archived VOD chat replay) continuation token and
/// [`LiveChatMode`] from a `/youtubei/v1/next` JSON payload.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `next_json` is malformed.
pub fn extract_live_chat_continuation(
    next_json: &str,
) -> Result<Option<(String, LiveChatMode)>, MediaError> {
    let root: Value = serde_json::from_str(next_json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube next json: {err}")))?;

    let mut found: Option<(String, LiveChatMode)> = None;
    find_live_chat_token_recursive(&root, &mut found);
    Ok(found)
}

/// Parses a `/youtubei/v1/live_chat/get_live_chat` or `get_live_chat_replay` JSON payload into a
/// [`LiveChatPage`].
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_innertube_live_chat_json(
    json: &str,
    mode: LiveChatMode,
) -> Result<LiveChatPage, MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("invalid live chat json: {err}")))?;

    let live_chat = root
        .pointer("/continuationContents/liveChatContinuation")
        .unwrap_or(&root);

    let mut entries = Vec::new();
    if let Some(actions) = live_chat.get("actions").and_then(Value::as_array) {
        for action in actions {
            if let Some(replay) = action.get("replayChatItemAction") {
                let offset_secs = replay
                    .get("videoOffsetTimeMsec")
                    .and_then(parse_u64_value)
                    .map(|ms| ms / 1000);
                if let Some(sub_actions) = replay.get("actions").and_then(Value::as_array) {
                    for sub in sub_actions {
                        if let Some(entry) = parse_chat_action(sub, offset_secs) {
                            entries.push(entry);
                        }
                    }
                }
            } else if let Some(entry) = parse_chat_action(action, None) {
                entries.push(entry);
            }
        }
    }

    let continuation = live_chat
        .get("continuations")
        .and_then(Value::as_array)
        .and_then(|arr| extract_next_chat_continuation(arr));

    Ok(LiveChatPage {
        entries,
        continuation,
        mode,
    })
}

/// Parses Most-Replayed heatmap intensity buckets from a `/youtubei/v1/next` JSON payload.
///
/// Supports both `frameworkUpdates.entityBatchUpdate.mutations[].payload.macroMarkersListEntity`
/// and legacy `heatMarkers[].heatMarkerRenderer` schemas.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `next_json` is malformed.
pub fn parse_innertube_heatmap_json(next_json: &str) -> Result<Vec<HeatmapBucket>, MediaError> {
    let root: Value = serde_json::from_str(next_json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube next json: {err}")))?;

    let mut buckets = Vec::new();
    if let Some(mutations) = root
        .pointer("/frameworkUpdates/entityBatchUpdate/mutations")
        .and_then(Value::as_array)
    {
        for mutation in mutations {
            let Some(list) = mutation
                .pointer("/payload/macroMarkersListEntity/markersList")
                .or_else(|| mutation.pointer("/payload/macroMarkersListEntity"))
            else {
                continue;
            };
            let is_heatmap = list
                .get("markerType")
                .and_then(Value::as_str)
                .is_none_or(|t| t == "MARKER_TYPE_HEATMAP");
            if !is_heatmap {
                continue;
            }
            if let Some(markers) = list.get("markers").and_then(Value::as_array) {
                for marker in markers {
                    if let Some(bucket) = parse_marker_bucket(marker) {
                        buckets.push(bucket);
                    }
                }
            }
        }
    }

    if buckets.is_empty() {
        collect_legacy_heat_markers(&root, &mut buckets);
    }

    buckets.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    Ok(buckets)
}

/// Parses channel community posts (`backstagePostRenderer` and `sharedPostRenderer`) from an
/// InnerTube `/youtubei/v1/browse` JSON payload.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_community_posts_json(
    browse_json: &str,
    fallback_channel: Option<&ChannelId>,
) -> Result<Vec<CommunityPost>, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid community posts json: {err}")))?;

    let mut posts = Vec::new();
    collect_community_posts_recursive(&root, fallback_channel, &mut posts);
    Ok(posts)
}

/// Finds the opaque `browseEndpoint.params` string for a channel tab matching any title in
/// `tab_titles` or URL suffix in `url_suffixes` (case-insensitive).
#[must_use]
pub fn find_channel_tab_params(
    browse_json: &str,
    tab_titles: &[&str],
    url_suffixes: &[&str],
) -> Option<String> {
    let root: Value = serde_json::from_str(browse_json).ok()?;
    let tabs = root
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs")
        .and_then(Value::as_array)?;
    for tab in tabs {
        let Some(renderer) = tab.get("tabRenderer") else {
            continue;
        };
        let title = renderer
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let web_url = renderer
            .pointer("/endpoint/commandMetadata/webCommandMetadata/url")
            .and_then(Value::as_str)
            .unwrap_or("");
        let title_match = tab_titles.iter().any(|t| title.eq_ignore_ascii_case(t));
        let url_match = url_suffixes
            .iter()
            .any(|s| web_url.to_ascii_lowercase().ends_with(s));
        if (title_match || url_match)
            && let Some(params) = renderer
                .pointer("/endpoint/browseEndpoint/params")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty())
        {
            return Some(params.to_owned());
        }
    }
    None
}

/// Extracts `(browse_id, optional_params)` from a `/youtubei/v1/navigation/resolve_url` JSON
/// response (used for resolving `/hashtag/<tag>` and `/post/<id>` endpoints).
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn extract_browse_endpoint_from_resolve_url(
    json: &str,
) -> Result<Option<(String, Option<String>)>, MediaError> {
    let root: Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("invalid resolve_url json: {err}")))?;
    let Some(ep) = root.pointer("/endpoint/browseEndpoint") else {
        return Ok(None);
    };
    let Some(browse_id) = ep
        .get("browseId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let params = ep
        .get("params")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(Some((browse_id.to_owned(), params)))
}

/// Parses video cards from an InnerTube `/youtubei/v1/browse` grid response (such as hashtag
/// exploration pages or channel video shelves).
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_video_grid_json(browse_json: &str) -> Result<Vec<VideoSummary>, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube browse json: {err}")))?;
    let mut videos = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_videos_recursive(&root, None, FeedKind::Videos, &mut seen, &mut videos);
    Ok(videos)
}

/// Parses playlist / release / podcast collection cards from a channel extended tab browse JSON.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_playlists_json(
    browse_json: &str,
) -> Result<Vec<PlaylistSummary>, MediaError> {
    Ok(parse_innertube_playlists_page_json(browse_json)?.items)
}

/// Parses one paginated page of channel `Videos`, `Shorts`, or `Live` items from an InnerTube
/// `/youtubei/v1/browse` initial tab response or `appendContinuationItemsAction` continuation
/// response, supporting 2026 `lockupViewModel`, `shortsLockupViewModel`, and legacy renderers.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_channel_videos_page_json(
    browse_json: &str,
    channel_id: &ChannelId,
    channel_name: &str,
    feed_kind: FeedKind,
) -> Result<ChannelVideosPage, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid channel videos browse json: {err}")))?;
    let scope = active_browse_content_scope(&root);
    let fallback = (channel_id, channel_name);
    let mut videos = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_videos_recursive(scope, Some(fallback), feed_kind, &mut seen, &mut videos);
    let continuation = extract_browse_continuation_token(&root);
    let items = videos
        .into_iter()
        .enumerate()
        .map(|(idx, mut video)| {
            video.kind = feed_kind;
            if let Some(ts) = video.published_unix {
                // Preserve YouTube's exact newest-first upload ordering when multiple videos
                // share the same coarse relative label (such as "1 month ago").
                video.published_unix = Some(ts.saturating_sub(idx as i64));
            }
            FeedItem { video, feed_kind }
        })
        .collect();
    Ok(ChannelVideosPage {
        items,
        continuation,
    })
}

/// Parses one paginated page of channel playlists, releases, or podcasts from an InnerTube
/// `/youtubei/v1/browse` response (including 2026 `lockupViewModel` playlist/podcast cards and
/// continuation tokens).
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_playlists_page_json(
    browse_json: &str,
) -> Result<ChannelPlaylistsPage, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube playlists json: {err}")))?;
    let scope = active_browse_content_scope(&root);
    let mut playlists = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_playlists_recursive(scope, &mut seen, &mut playlists);
    let continuation = extract_browse_continuation_token(&root);
    Ok(ChannelPlaylistsPage {
        items: playlists,
        continuation,
    })
}

/// Parses one paginated page of channel community posts (`backstagePostRenderer` and
/// `sharedPostRenderer`) plus its optional continuation token.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_posts_page_json(
    browse_json: &str,
    fallback_channel: Option<&ChannelId>,
) -> Result<ChannelPostsPage, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid community posts json: {err}")))?;
    let scope = active_browse_content_scope(&root);
    let mut posts = Vec::new();
    collect_community_posts_recursive(scope, fallback_channel, &mut posts);
    let continuation = extract_browse_continuation_token(&root);
    Ok(ChannelPostsPage {
        items: posts,
        continuation,
    })
}

/// Parses featured videos, shorts, and playlists from a channel's `Home` tab browse JSON.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_channel_home_json(
    browse_json: &str,
    channel_id: &ChannelId,
    channel_name: &str,
) -> Result<ChannelHomeData, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid channel home json: {err}")))?;
    let scope = active_browse_content_scope(&root);
    let fallback = (channel_id, channel_name);
    let mut videos = Vec::new();
    let mut seen_videos = std::collections::HashSet::new();
    collect_videos_recursive(
        scope,
        Some(fallback),
        FeedKind::Videos,
        &mut seen_videos,
        &mut videos,
    );
    let mut playlists = Vec::new();
    let mut seen_playlists = std::collections::HashSet::new();
    collect_playlists_recursive(scope, &mut seen_playlists, &mut playlists);
    Ok(ChannelHomeData { videos, playlists })
}

/// Parses one paginated page of a remote public playlist (`VL<playlistId>`) supporting both 2026
/// `pageHeaderRenderer` + `lockupViewModel` and legacy `playlistHeaderRenderer` +
/// `playlistVideoRenderer`.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_remote_playlist_page_json(
    browse_json: &str,
    playlist_id: &PlaylistId,
    start_index: usize,
) -> Result<RemotePlaylistPage, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid remote playlist json: {err}")))?;
    let scope = active_browse_content_scope(&root);

    let mut videos = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_videos_recursive(scope, None, FeedKind::Videos, &mut seen, &mut videos);

    let entries: Vec<PlaylistEntry> = videos
        .into_iter()
        .enumerate()
        .map(|(offset, video)| {
            let position = start_index + offset;
            PlaylistEntry {
                entry_id: format!("{}:{position}", video.id.as_str()),
                video,
                position,
                added_at_unix: 0,
            }
        })
        .collect();

    let title = extract_playlist_header_title(&root)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Playlist {}", playlist_id.as_str()));
    let description = extract_playlist_header_description(&root).unwrap_or_default();
    let item_count = extract_playlist_header_count(&root).unwrap_or(entries.len());
    let continuation = extract_browse_continuation_token(&root);

    let thumbnail_url = extract_playlist_header_thumbnail(&root)
        .or_else(|| entries.first().and_then(|e| e.video.thumbnail_url.clone()));

    Ok(RemotePlaylistPage {
        summary: PlaylistSummary {
            id: playlist_id.clone(),
            title,
            description,
            item_count,
            thumbnail_url,
            is_local: false,
            is_protected: false,
            updated_at_unix: 0,
        },
        entries,
        continuation,
    })
}

/// Extracts the next InnerTube browse continuation token from either
/// `onResponseReceivedActions[].appendContinuationItemsAction` or the selected tab's content.
#[must_use]
pub fn extract_browse_continuation_token(root: &Value) -> Option<String> {
    let scope = active_browse_content_scope(root);
    let mut found = None;
    find_browse_continuation_recursive(scope, &mut found);
    found
}

/// Normalizes a user-supplied hashtag by trimming whitespace and leading `#` characters.
#[must_use]
pub fn normalize_hashtag(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('#')
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn find_live_chat_token_recursive(val: &Value, out: &mut Option<(String, LiveChatMode)>) {
    if out.is_some() {
        return;
    }
    match val {
        Value::Object(map) => {
            if let Some(lc) = map.get("liveChatRenderer") {
                if let Some(sub_items) = lc
                    .pointer("/header/liveChatHeaderRenderer/viewSelector/sortFilterSubMenuRenderer/subMenuItems")
                    .and_then(Value::as_array)
                {
                    for item in sub_items {
                        if let Some((tok, mode)) =
                            extract_chat_continuation_obj(item.get("continuation"))
                        {
                            *out = Some((tok, mode));
                            return;
                        }
                    }
                }
                if let Some(conts) = lc.get("continuations").and_then(Value::as_array) {
                    for c in conts {
                        if let Some((tok, mode)) = extract_chat_continuation_obj(Some(c)) {
                            *out = Some((tok, mode));
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                find_live_chat_token_recursive(v, out);
                if out.is_some() {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                find_live_chat_token_recursive(item, out);
                if out.is_some() {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn extract_chat_continuation_obj(val: Option<&Value>) -> Option<(String, LiveChatMode)> {
    let v = val?;
    if let Some(tok) = v
        .pointer("/reloadContinuationData/continuation")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some((tok.to_owned(), LiveChatMode::Live));
    }
    if let Some(tok) = v
        .pointer("/liveChatReplayContinuationData/continuation")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some((tok.to_owned(), LiveChatMode::Replay));
    }
    if let Some(tok) = v
        .pointer("/invalidationContinuationData/continuation")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some((tok.to_owned(), LiveChatMode::Live));
    }
    if let Some(tok) = v
        .pointer("/timedContinuationData/continuation")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some((tok.to_owned(), LiveChatMode::Live));
    }
    None
}

fn extract_next_chat_continuation(continuations: &[Value]) -> Option<String> {
    for c in continuations {
        for ptr in [
            "/invalidationContinuationData/continuation",
            "/timedContinuationData/continuation",
            "/liveChatReplayContinuationData/continuation",
            "/playerSeekContinuationData/continuation",
            "/reloadContinuationData/continuation",
        ] {
            if let Some(tok) = c
                .pointer(ptr)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(tok.to_owned());
            }
        }
    }
    None
}

fn parse_chat_action(action: &Value, video_offset_secs: Option<u64>) -> Option<LiveChatEntry> {
    let item = action.pointer("/addChatItemAction/item")?;
    if let Some(r) = item.get("liveChatTextMessageRenderer") {
        return map_chat_renderer(r, video_offset_secs, None);
    }
    if let Some(r) = item.get("liveChatPaidMessageRenderer") {
        let amount = r
            .get("purchaseAmountText")
            .map(extract_text)
            .filter(|s| !s.trim().is_empty());
        return map_chat_renderer(r, video_offset_secs, amount);
    }
    if let Some(r) = item.get("liveChatMembershipItemRenderer") {
        let badge = r
            .get("headerPrimaryText")
            .or_else(|| r.get("headerSubtext"))
            .map(extract_text)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| Some("Member".to_owned()));
        return map_chat_renderer(r, video_offset_secs, badge);
    }
    if let Some(r) = item.get("liveChatPaidStickerRenderer") {
        let amount = r
            .get("purchaseAmountText")
            .map(extract_text)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| Some("Sticker".to_owned()));
        return map_chat_renderer(r, video_offset_secs, amount);
    }
    None
}

fn map_chat_renderer(
    r: &Value,
    video_offset_secs: Option<u64>,
    highlight_badge: Option<String>,
) -> Option<LiveChatEntry> {
    let id = r
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let author = r
        .get("authorName")
        .map(extract_text)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Viewer".to_owned());
    let author_channel_id = r
        .get("authorExternalChannelId")
        .and_then(Value::as_str)
        .and_then(|s| ChannelId::try_new(s).ok());
    let author_avatar_url = r
        .pointer("/authorPhoto/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());

    let mut text = r.get("message").map(extract_text).unwrap_or_default();
    if text.trim().is_empty()
        && let Some(ref badge) = highlight_badge
    {
        text = badge.clone();
    }
    if text.trim().is_empty() {
        return None;
    }

    let timestamp_label = r.get("timestampText").map(extract_text).unwrap_or_default();

    let mut is_owner = false;
    let mut is_moderator = false;
    let mut is_member = false;
    if let Some(badges) = r.get("authorBadges").and_then(Value::as_array) {
        for badge in badges {
            let Some(br) = badge.get("liveChatAuthorBadgeRenderer") else {
                continue;
            };
            let icon_type = br
                .pointer("/icon/iconType")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tooltip = br
                .get("tooltip")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if icon_type == "OWNER" || tooltip.contains("owner") {
                is_owner = true;
            } else if icon_type == "MODERATOR" || tooltip.contains("moderator") {
                is_moderator = true;
            } else if br.get("customThumbnail").is_some() || tooltip.contains("member") {
                is_member = true;
            }
        }
    }

    Some(LiveChatEntry {
        id,
        author,
        author_channel_id,
        author_avatar_url,
        text,
        timestamp_label,
        video_offset_secs,
        is_owner,
        is_moderator,
        is_member,
        highlight_badge,
    })
}

fn parse_marker_bucket(marker: &Value) -> Option<HeatmapBucket> {
    let start_ms = marker
        .get("startMillis")
        .or_else(|| marker.get("timeRangeStartMillis"))
        .and_then(parse_f64_value)?;
    let dur_ms = marker
        .get("durationMillis")
        .or_else(|| marker.get("markerDurationMillis"))
        .and_then(parse_f64_value)?;
    let intensity = marker
        .get("intensityScoreNormalized")
        .or_else(|| marker.get("heatMarkerIntensityScoreNormalized"))
        .and_then(parse_f64_value)?;
    if !start_ms.is_finite() || !dur_ms.is_finite() || !intensity.is_finite() {
        return None;
    }
    Some(HeatmapBucket {
        start_secs: (start_ms / 1000.0).max(0.0),
        duration_secs: (dur_ms / 1000.0).max(0.0),
        intensity: (intensity as f32).clamp(0.0, 1.0),
    })
}

fn collect_legacy_heat_markers(val: &Value, out: &mut Vec<HeatmapBucket>) {
    match val {
        Value::Object(map) => {
            if let Some(renderer) = map.get("heatMarkerRenderer")
                && let Some(bucket) = parse_marker_bucket(renderer)
            {
                out.push(bucket);
                return;
            }
            for v in map.values() {
                collect_legacy_heat_markers(v, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_legacy_heat_markers(item, out);
            }
        }
        _ => {}
    }
}

fn collect_community_posts_recursive(
    val: &Value,
    fallback_channel: Option<&ChannelId>,
    out: &mut Vec<CommunityPost>,
) {
    match val {
        Value::Object(map) => {
            if let Some(post) = map
                .get("backstagePostRenderer")
                .or_else(|| map.get("sharedPostRenderer"))
                && let Some(mapped) = map_backstage_post(post, fallback_channel)
            {
                out.push(mapped);
                return;
            }
            for v in map.values() {
                collect_community_posts_recursive(v, fallback_channel, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_community_posts_recursive(item, fallback_channel, out);
            }
        }
        _ => {}
    }
}

fn map_backstage_post(post: &Value, fallback_channel: Option<&ChannelId>) -> Option<CommunityPost> {
    let post_id = post
        .get("postId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let text = post
        .get("contentText")
        .map(extract_text)
        .unwrap_or_default();
    let channel_name = post
        .get("authorText")
        .map(extract_text)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Unknown Channel".to_owned());
    let channel_id = post
        .pointer("/authorEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .and_then(|s| ChannelId::try_new(s).ok())
        .or_else(|| fallback_channel.cloned())
        .or_else(|| ChannelId::try_new("UCunknown").ok())?;
    let channel_avatar_url = post
        .pointer("/authorThumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    let published_label = post
        .get("publishedTimeText")
        .map(extract_text)
        .unwrap_or_default();
    let like_count = post
        .get("voteCount")
        .map(extract_text)
        .and_then(|s| parse_compact_u64(&s));
    let comment_count = post
        .pointer("/actionButtons/commentActionButtonsRenderer/replyButton/buttonRenderer/text")
        .map(extract_text)
        .and_then(|s| parse_compact_u64(&s));

    let mut image_urls = Vec::new();
    let mut attached_video = None;
    let mut poll_choices = Vec::new();

    if let Some(att) = post.get("backstageAttachment") {
        if let Some(url) = att
            .pointer("/backstageImageRenderer/image/thumbnails")
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(normalize_thumbnail_url)
            .filter(|u| !u.is_empty())
        {
            image_urls.push(url);
        }
        if let Some(images) = att
            .pointer("/postMultiImageRenderer/images")
            .and_then(Value::as_array)
        {
            for img in images {
                if let Some(url) = img
                    .pointer("/backstageImageRenderer/image/thumbnails")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.last())
                    .and_then(|t| t.get("url"))
                    .and_then(Value::as_str)
                    .map(normalize_thumbnail_url)
                    .filter(|u| !u.is_empty())
                {
                    image_urls.push(url);
                }
            }
        }
        if let Some(vr) = att.get("videoRenderer") {
            attached_video = map_video_renderer(vr);
        }
        if let Some(choices) = att
            .pointer("/pollRenderer/choices")
            .and_then(Value::as_array)
        {
            for choice in choices {
                let label = choice.get("text").map(extract_text).unwrap_or_default();
                if !label.trim().is_empty() {
                    poll_choices.push(label);
                }
            }
        }
    }

    Some(CommunityPost {
        post_id,
        channel_id,
        channel_name,
        channel_avatar_url,
        text,
        published_label,
        published_unix: None,
        like_count,
        comment_count,
        image_urls,
        attached_video,
        poll_choices,
    })
}

fn active_browse_content_scope(root: &Value) -> &Value {
    if let Some(actions) = root.get("onResponseReceivedActions") {
        return actions;
    }
    if let Some(actions) = root.get("onResponseReceivedEndpoints") {
        return actions;
    }
    if let Some(tabs) = root
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs")
        .and_then(Value::as_array)
        && let Some(selected_content) = tabs.iter().find_map(|tab| {
            let tr = tab.get("tabRenderer")?;
            if tr.get("selected").and_then(Value::as_bool) == Some(true) {
                tr.get("content")
            } else {
                None
            }
        })
    {
        return selected_content;
    }
    root
}

fn find_browse_continuation_recursive(val: &Value, out: &mut Option<String>) {
    match val {
        Value::Object(map) => {
            if let Some(cir) = map.get("continuationItemRenderer") {
                for ptr in [
                    "/continuationEndpoint/continuationCommand/token",
                    "/continuationEndpoint/commandExecutorCommand/commands/1/continuationCommand/token",
                    "/continuationEndpoint/commandExecutorCommand/commands/0/continuationCommand/token",
                    "/button/buttonRenderer/command/continuationCommand/token",
                ] {
                    if let Some(tok) = cir
                        .pointer(ptr)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        *out = Some(tok.to_owned());
                        return;
                    }
                }
            }
            if let Some(cmd) = map.get("continuationCommand")
                && let Some(tok) = cmd
                    .get("token")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let is_browse = cmd
                    .get("request")
                    .and_then(Value::as_str)
                    .is_none_or(|r| r == "CONTINUATION_REQUEST_TYPE_BROWSE");
                if is_browse {
                    *out = Some(tok.to_owned());
                    return;
                }
            }
            for v in map.values() {
                find_browse_continuation_recursive(v, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                find_browse_continuation_recursive(item, out);
            }
        }
        _ => {}
    }
}

fn extract_playlist_header_title(root: &Value) -> Option<String> {
    for ptr in [
        "/header/pageHeaderRenderer/pageTitle",
        "/header/pageHeaderRenderer/content/pageHeaderViewModel/title/dynamicTextViewModel/text/content",
        "/metadata/playlistMetadataRenderer/title",
    ] {
        if let Some(s) = root
            .pointer(ptr)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_owned());
        }
    }
    root.pointer("/header/playlistHeaderRenderer/title")
        .map(extract_text)
        .filter(|s| !s.trim().is_empty())
}

fn extract_playlist_header_description(root: &Value) -> Option<String> {
    for ptr in [
        "/header/pageHeaderRenderer/content/pageHeaderViewModel/description/descriptionPreviewViewModel/description/content",
        "/metadata/playlistMetadataRenderer/description",
    ] {
        if let Some(s) = root
            .pointer(ptr)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_owned());
        }
    }
    root.pointer("/header/playlistHeaderRenderer/descriptionText")
        .map(extract_text)
        .filter(|s| !s.trim().is_empty())
}

fn extract_playlist_header_thumbnail(root: &Value) -> Option<String> {
    for ptr in [
        "/header/pageHeaderRenderer/content/pageHeaderViewModel/heroImage/contentPreviewImageViewModel/image/sources",
        "/header/playlistHeaderRenderer/playlistHeaderBanner/heroPlaylistThumbnailRenderer/thumbnail/thumbnails",
        "/microformat/microformatDataRenderer/thumbnail/thumbnails",
    ] {
        if let Some(url) = root
            .pointer(ptr)
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(normalize_thumbnail_url)
            .filter(|u| !u.is_empty())
        {
            return Some(url);
        }
    }
    None
}

fn extract_playlist_header_count(root: &Value) -> Option<usize> {
    if let Some(rows) = root
        .pointer("/header/pageHeaderRenderer/content/pageHeaderViewModel/metadata/contentMetadataViewModel/metadataRows")
        .and_then(Value::as_array)
    {
        for row in rows {
            if let Some(parts) = row.get("metadataParts").and_then(Value::as_array) {
                for part in parts {
                    if let Some(txt) = part.pointer("/text/content").and_then(Value::as_str) {
                        let lower = txt.to_ascii_lowercase();
                        if (lower.contains("video") || lower.contains("episode"))
                            && let Some(cnt) = parse_compact_u64(txt)
                            && let Ok(n) = usize::try_from(cnt)
                        {
                            return Some(n);
                        }
                    }
                }
            }
        }
    }
    root.pointer("/header/playlistHeaderRenderer/numVideosText")
        .map(extract_text)
        .and_then(|s| parse_compact_u64(&s))
        .and_then(|v| usize::try_from(v).ok())
}

fn collect_videos_recursive(
    val: &Value,
    fallback_channel: Option<(&ChannelId, &str)>,
    feed_kind: FeedKind,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<VideoSummary>,
) {
    match val {
        Value::Object(map) => {
            for key in [
                "videoRenderer",
                "gridVideoRenderer",
                "compactVideoRenderer",
                "videoCardRenderer",
                "playlistVideoRenderer",
            ] {
                if let Some(vr) = map.get(key)
                    && let Some(mut video) = map_video_renderer(vr)
                {
                    apply_fallback_channel(&mut video, fallback_channel);
                    video.kind = feed_kind;
                    if seen.insert(video.id.as_str().to_owned()) {
                        out.push(video);
                    }
                    return;
                }
            }
            if let Some(slv) = map.get("shortsLockupViewModel")
                && let Some(video) = map_shorts_lockup(slv, fallback_channel)
            {
                if seen.insert(video.id.as_str().to_owned()) {
                    out.push(video);
                }
                return;
            }
            if let Some(reel) = map.get("reelItemRenderer")
                && let Some(video) = map_reel_item_renderer(reel, fallback_channel)
            {
                if seen.insert(video.id.as_str().to_owned()) {
                    out.push(video);
                }
                return;
            }
            if let Some(lv) = map.get("lockupViewModel")
                && let Some(video) = map_lockup_video(lv, fallback_channel, feed_kind)
            {
                if seen.insert(video.id.as_str().to_owned()) {
                    out.push(video);
                }
                return;
            }
            for v in map.values() {
                collect_videos_recursive(v, fallback_channel, feed_kind, seen, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_videos_recursive(item, fallback_channel, feed_kind, seen, out);
            }
        }
        _ => {}
    }
}

fn apply_fallback_channel(video: &mut VideoSummary, fallback_channel: Option<(&ChannelId, &str)>) {
    if let Some((fb_id, fb_name)) = fallback_channel {
        if video.channel_id.as_str() == "UCunknown" {
            video.channel_id = fb_id.clone();
        }
        if (video.channel_name == "Unknown Channel" || video.channel_name.trim().is_empty())
            && !fb_name.trim().is_empty()
        {
            video.channel_name = fb_name.to_owned();
        }
    }
}

fn is_metadata_non_channel_text(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if lower == "live"
        || lower == "upcoming"
        || lower == "new"
        || lower == "no views"
        || lower.ends_with(" ago")
        || lower.starts_with("streamed ")
        || lower.starts_with("premiered ")
        || lower.starts_with("scheduled for ")
        || lower.starts_with("premieres ")
        || lower.contains(" views")
        || lower.ends_with(" view")
        || lower.contains(" watching")
        || lower.contains(" waiting")
    {
        return true;
    }
    false
}

fn map_shorts_lockup(
    slv: &Value,
    fallback_channel: Option<(&ChannelId, &str)>,
) -> Option<VideoSummary> {
    let raw_id = slv
        .pointer("/onTap/innertubeCommand/reelWatchEndpoint/videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            slv.get("entityId")
                .and_then(Value::as_str)
                .and_then(|eid| eid.strip_prefix("shorts-shelf-item-"))
        })?;
    let id = VideoId::try_new(raw_id).ok()?;

    let title = slv
        .pointer("/overlayMetadata/primaryText/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            slv.get("accessibilityText")
                .and_then(Value::as_str)
                .map(|acc| {
                    acc.strip_suffix(" - play Short")
                        .unwrap_or(acc)
                        .trim()
                        .to_owned()
                })
                .filter(|s| !s.is_empty())
        })?;

    let view_count = slv
        .pointer("/overlayMetadata/secondRow/metadataParts/0/text/content")
        .or_else(|| slv.pointer("/overlayMetadata/secondaryText/content"))
        .and_then(Value::as_str)
        .and_then(parse_compact_u64);

    let thumbnail_url = slv
        .pointer("/thumbnailViewModel/thumbnailViewModel/image/sources")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .or_else(|| {
            slv.pointer("/onTap/innertubeCommand/reelWatchEndpoint/thumbnail/thumbnails")
                .and_then(Value::as_array)
                .and_then(|arr| arr.last())
                .and_then(|t| t.get("url"))
                .and_then(Value::as_str)
        })
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| {
            Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                id.as_str()
            ))
        });

    let channel_id = fallback_channel
        .map(|(cid, _)| cid.clone())
        .or_else(|| ChannelId::try_new("UCunknown").ok())?;
    let channel_name = fallback_channel
        .map(|(_, name)| name.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Channel")
        .to_owned();

    Some(VideoSummary {
        id,
        title,
        channel_id,
        channel_name,
        duration_secs: None,
        view_count,
        published_unix: None,
        thumbnail_url,
        kind: FeedKind::Shorts,
        is_live: false,
        is_upcoming: false,
    })
}

fn map_reel_item_renderer(
    reel: &Value,
    fallback_channel: Option<(&ChannelId, &str)>,
) -> Option<VideoSummary> {
    let raw_id = reel.get("videoId").and_then(Value::as_str)?;
    let id = VideoId::try_new(raw_id).ok()?;
    let title = reel
        .get("headline")
        .map(extract_text)
        .filter(|s| !s.trim().is_empty())?;
    let view_count = reel
        .get("viewCountText")
        .map(extract_text)
        .and_then(|s| parse_compact_u64(&s));
    let thumbnail_url = reel
        .pointer("/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| {
            Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                id.as_str()
            ))
        });
    let channel_id = fallback_channel
        .map(|(cid, _)| cid.clone())
        .or_else(|| ChannelId::try_new("UCunknown").ok())?;
    let channel_name = fallback_channel
        .map(|(_, name)| name.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Channel")
        .to_owned();
    Some(VideoSummary {
        id,
        title,
        channel_id,
        channel_name,
        duration_secs: None,
        view_count,
        published_unix: None,
        thumbnail_url,
        kind: FeedKind::Shorts,
        is_live: false,
        is_upcoming: false,
    })
}

fn map_video_renderer(vr: &Value) -> Option<VideoSummary> {
    let raw_id = vr.get("videoId").and_then(Value::as_str)?;
    let id = VideoId::try_new(raw_id).ok()?;
    let title = vr.get("title").map(extract_text).unwrap_or_default();
    if title.trim().is_empty() {
        return None;
    }
    let owner = vr
        .get("ownerText")
        .or_else(|| vr.get("shortBylineText"))
        .or_else(|| vr.get("longBylineText"))
        .or_else(|| vr.get("bylineText"));
    let channel_name = owner
        .map(extract_text)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Unknown Channel".to_owned());
    let channel_id = owner
        .and_then(|o| o.pointer("/runs/0/navigationEndpoint/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .and_then(|cid| ChannelId::try_new(cid).ok())
        .or_else(|| ChannelId::try_new("UCunknown").ok())?;
    let duration_secs = vr
        .get("lengthText")
        .map(extract_text)
        .and_then(|s| parse_duration_hms(&s))
        .or_else(|| {
            vr.get("thumbnailOverlays")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter().find_map(|o| {
                        o.pointer("/thumbnailOverlayTimeStatusRenderer/text")
                            .map(extract_text)
                            .and_then(|s| parse_duration_hms(&s))
                    })
                })
        });
    let view_count = vr
        .get("viewCountText")
        .or_else(|| vr.get("shortViewCountText"))
        .or_else(|| vr.get("metadataText"))
        .map(extract_text)
        .and_then(|s| parse_compact_u64(&s));
    let thumbnail_url = vr
        .pointer("/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| {
            Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                id.as_str()
            ))
        });

    let published_unix = vr
        .get("publishedTimeText")
        .map(extract_text)
        .and_then(|s| parse_relative_time_unix(&s, current_unix_secs()));

    Some(VideoSummary {
        id,
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count,
        published_unix,
        thumbnail_url,
        kind: FeedKind::Videos,
        is_live: duration_secs.is_none()
            && vr
                .get("badges")
                .and_then(Value::as_array)
                .is_some_and(|arr| {
                    arr.iter().any(|b| {
                        b.pointer("/metadataBadgeRenderer/style")
                            .and_then(Value::as_str)
                            == Some("BADGE_STYLE_TYPE_LIVE_NOW")
                    })
                }),
        is_upcoming: false,
    })
}

fn map_lockup_video(
    lv: &Value,
    fallback_channel: Option<(&ChannelId, &str)>,
    feed_kind: FeedKind,
) -> Option<VideoSummary> {
    let content_type = lv.get("contentType").and_then(Value::as_str).unwrap_or("");
    if content_type != "LOCKUP_CONTENT_TYPE_VIDEO" && content_type != "LOCKUP_CONTENT_TYPE_SHORTS" {
        return None;
    }
    let raw_id = lv.get("contentId").and_then(Value::as_str)?;
    let id = VideoId::try_new(raw_id).ok()?;
    let meta = lv.pointer("/metadata/lockupMetadataViewModel")?;
    let title = meta
        .pointer("/title/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();

    let mut channel_name = meta
        .pointer("/image/decoratedAvatarViewModel/a11yLabel")
        .and_then(Value::as_str)
        .and_then(|s| s.strip_prefix("Go to channel "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_default();
    let mut channel_id: Option<ChannelId> = meta
        .pointer(
            "/image/decoratedAvatarViewModel/rendererContext/commandContext/onTap/innertubeCommand/browseEndpoint/browseId",
        )
        .and_then(Value::as_str)
        .and_then(|cid| ChannelId::try_new(cid).ok());
    let mut view_count = None;
    let mut published_unix = None;
    let mut watching_live = false;
    let mut upcoming = false;
    let now_unix = current_unix_secs();

    if let Some(rows) = meta
        .pointer("/metadata/contentMetadataViewModel/metadataRows")
        .and_then(Value::as_array)
    {
        for (row_idx, row) in rows.iter().enumerate() {
            let Some(parts) = row.get("metadataParts").and_then(Value::as_array) else {
                continue;
            };
            for part in parts {
                let text = part
                    .pointer("/text/content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if text.is_empty() {
                    continue;
                }
                let lower = text.to_ascii_lowercase();
                if row_idx == 0 && channel_name.is_empty() && !is_metadata_non_channel_text(text) {
                    channel_name = text.to_owned();
                }
                if channel_id.is_none()
                    && let Some(cid) = part
                        .pointer(
                            "/text/commandRuns/0/onTap/innertubeCommand/browseEndpoint/browseId",
                        )
                        .and_then(Value::as_str)
                        .and_then(|c| ChannelId::try_new(c).ok())
                {
                    channel_id = Some(cid);
                }
                if view_count.is_none() && (lower.contains("view") || lower.contains("watching")) {
                    view_count = parse_compact_u64(text);
                }
                if published_unix.is_none()
                    && let Some(ts) = parse_relative_time_unix(text, now_unix)
                {
                    published_unix = Some(ts);
                }
                if lower.contains("watching") {
                    watching_live = true;
                }
                if lower.starts_with("scheduled for ")
                    || lower.starts_with("premieres ")
                    || lower == "upcoming"
                {
                    upcoming = true;
                }
            }
        }
    }

    if channel_name.is_empty() {
        channel_name = fallback_channel
            .map(|(_, name)| name.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Channel")
            .to_owned();
    }
    let channel_id = channel_id
        .or_else(|| fallback_channel.map(|(cid, _)| cid.clone()))
        .or_else(|| ChannelId::try_new("UCunknown").ok())?;

    let mut duration_secs = None;
    let mut live_badge = false;
    if let Some(overlays) = lv
        .pointer("/contentImage/thumbnailViewModel/overlays")
        .and_then(Value::as_array)
    {
        for overlay in overlays {
            let badge_arrays = [
                overlay.pointer("/thumbnailBottomOverlayViewModel/badges"),
                overlay.pointer("/thumbnailOverlayBadgeViewModel/thumbnailBadges"),
            ];
            for arr_opt in badge_arrays {
                if let Some(badges) = arr_opt.and_then(Value::as_array) {
                    for badge in badges {
                        if let Some(txt) = badge
                            .pointer("/thumbnailBadgeViewModel/text")
                            .and_then(Value::as_str)
                            .map(str::trim)
                        {
                            if txt.eq_ignore_ascii_case("LIVE") {
                                live_badge = true;
                            } else if txt.eq_ignore_ascii_case("UPCOMING")
                                || txt.eq_ignore_ascii_case("PREMIERE")
                            {
                                upcoming = true;
                            } else if duration_secs.is_none() {
                                duration_secs = parse_duration_hms(txt);
                            }
                        }
                    }
                }
            }
        }
    }

    let thumbnail_url = lv
        .pointer("/contentImage/thumbnailViewModel/image/sources")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| {
            Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                id.as_str()
            ))
        });

    let resolved_kind = if content_type == "LOCKUP_CONTENT_TYPE_SHORTS" {
        FeedKind::Shorts
    } else {
        feed_kind
    };

    Some(VideoSummary {
        id,
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count,
        published_unix,
        thumbnail_url,
        kind: resolved_kind,
        is_live: duration_secs.is_none() && (live_badge || watching_live),
        is_upcoming: upcoming,
    })
}

fn collect_playlists_recursive(
    val: &Value,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<PlaylistSummary>,
) {
    match val {
        Value::Object(map) => {
            for key in ["gridPlaylistRenderer", "playlistRenderer"] {
                if let Some(pr) = map.get(key)
                    && let Some(pl) = map_playlist_renderer(pr)
                {
                    if seen.insert(pl.id.as_str().to_owned()) {
                        out.push(pl);
                    }
                    return;
                }
            }
            if let Some(lv) = map.get("lockupViewModel")
                && let Some(pl) = map_lockup_playlist(lv)
            {
                if seen.insert(pl.id.as_str().to_owned()) {
                    out.push(pl);
                }
                return;
            }
            for v in map.values() {
                collect_playlists_recursive(v, seen, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_playlists_recursive(item, seen, out);
            }
        }
        _ => {}
    }
}

fn map_playlist_renderer(pr: &Value) -> Option<PlaylistSummary> {
    let raw_id = pr.get("playlistId").and_then(Value::as_str)?;
    let id = PlaylistId::try_new(raw_id).ok()?;
    let title = pr.get("title").map(extract_text).unwrap_or_default();
    if title.trim().is_empty() {
        return None;
    }
    let item_count = pr
        .get("videoCount")
        .and_then(parse_u64_value)
        .or_else(|| {
            pr.get("videoCountText")
                .map(extract_text)
                .and_then(|s| parse_compact_u64(&s))
        })
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    let thumbnail_url = pr
        .pointer("/thumbnails/0/thumbnails")
        .or_else(|| pr.pointer("/thumbnail/thumbnails"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| {
            pr.pointer("/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|vid| !vid.is_empty())
                .map(|vid| format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"))
        });
    Some(PlaylistSummary {
        id,
        title,
        description: String::new(),
        item_count,
        thumbnail_url,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    })
}

fn map_lockup_playlist(lv: &Value) -> Option<PlaylistSummary> {
    let content_type = lv.get("contentType").and_then(Value::as_str).unwrap_or("");
    if !content_type.contains("PLAYLIST")
        && !content_type.contains("PODCAST")
        && !content_type.contains("ALBUM")
    {
        return None;
    }
    let raw_id = lv.get("contentId").and_then(Value::as_str)?;
    let id = PlaylistId::try_new(raw_id).ok()?;
    let title = lv
        .pointer("/metadata/lockupMetadataViewModel/title/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();

    let thumbnail_url = lv
        .pointer(
            "/contentImage/collectionThumbnailViewModel/primaryThumbnail/thumbnailViewModel/image/sources",
        )
        .or_else(|| lv.pointer("/contentImage/thumbnailViewModel/image/sources"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty())
        .or_else(|| {
            lv.pointer(
                "/itemPlayback/inlinePlayerData/onSelect/innertubeCommand/watchEndpoint/videoId",
            )
            .or_else(|| {
                lv.pointer(
                    "/rendererContext/commandContext/onTap/innertubeCommand/watchEndpoint/videoId",
                )
            })
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|vid| !vid.is_empty())
            .map(|vid| format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"))
        });

    let mut item_count = lv
        .pointer("/contentImage/collectionThumbnailViewModel/primaryThumbnail/thumbnailViewModel/overlays")
        .and_then(Value::as_array)
        .and_then(|overlays| {
            overlays.iter().find_map(|overlay| {
                overlay
                    .pointer("/thumbnailOverlayBadgeViewModel/thumbnailBadges")
                    .or_else(|| overlay.pointer("/thumbnailBottomOverlayViewModel/badges"))
                    .and_then(Value::as_array)
                    .and_then(|badges| {
                        badges.iter().find_map(|badge| {
                            badge
                                .pointer("/thumbnailBadgeViewModel/text")
                                .and_then(Value::as_str)
                                .and_then(parse_compact_u64)
                        })
                    })
            })
        })
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);

    let mut description_parts = Vec::new();
    if let Some(rows) = lv
        .pointer("/metadata/lockupMetadataViewModel/metadata/contentMetadataViewModel/metadataRows")
        .and_then(Value::as_array)
    {
        for row in rows {
            if let Some(parts) = row.get("metadataParts").and_then(Value::as_array) {
                for part in parts {
                    if let Some(txt) = part
                        .pointer("/text/content")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let lower = txt.to_ascii_lowercase();
                        if item_count == 0
                            && (lower.contains("video") || lower.contains("episode"))
                            && let Some(cnt) = parse_compact_u64(txt)
                            && let Ok(n) = usize::try_from(cnt)
                        {
                            item_count = n;
                        }
                        if !lower.eq("playlist")
                            && !lower.eq("view full playlist")
                            && !lower.eq("view full podcast")
                            && !lower.eq("view full course")
                        {
                            description_parts.push(txt.to_owned());
                        }
                    }
                }
            }
        }
    }

    Some(PlaylistSummary {
        id,
        title,
        description: description_parts.join(" | "),
        item_count,
        thumbnail_url,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    })
}

fn extract_text(val: &Value) -> String {
    if let Some(simple) = val.get("simpleText").and_then(Value::as_str) {
        return simple.to_owned();
    }
    if let Some(runs) = val.get("runs").and_then(Value::as_array) {
        let mut out = String::new();
        for run in runs {
            if let Some(t) = run.get("text").and_then(Value::as_str) {
                out.push_str(t);
            }
        }
        return out;
    }
    val.as_str().map(str::to_owned).unwrap_or_default()
}

fn parse_u64_value(val: &Value) -> Option<u64> {
    val.as_u64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn parse_f64_value(val: &Value) -> Option<f64> {
    val.as_f64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

fn parse_compact_u64(raw: &str) -> Option<u64> {
    let cleaned = raw.trim().replace(',', "");
    let token = cleaned
        .split_whitespace()
        .find(|tok| tok.chars().any(|c| c.is_ascii_digit()))?;
    let upper = token.to_ascii_uppercase();
    let (num_part, mult) = if let Some(n) = upper.strip_suffix('K') {
        (n, 1_000.0)
    } else if let Some(n) = upper.strip_suffix('M') {
        (n, 1_000_000.0)
    } else if let Some(n) = upper.strip_suffix('B') {
        (n, 1_000_000_000.0)
    } else {
        (upper.as_str(), 1.0)
    };
    let digits: String = num_part
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    digits
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| (v * mult).round() as u64)
}

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parses a human-readable relative YouTube publish timestamp (such as `"3 hours ago"`,
/// `"Streamed 1 day ago"`, `"2 weeks ago"`, `"1 month ago"`, `"1 year ago"`, or `"just now"`)
/// into an approximate Unix timestamp relative to `now_unix` for cross-channel chronological
/// sorting when Atom/RSS timestamps are unavailable.
#[must_use]
pub fn parse_relative_time_unix(raw: &str, now_unix: i64) -> Option<i64> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let cleaned = lower
        .strip_prefix("streamed ")
        .or_else(|| lower.strip_prefix("premiered "))
        .or_else(|| lower.strip_prefix("updated "))
        .unwrap_or(lower.as_str())
        .trim();
    if cleaned == "just now" || cleaned == "live now" {
        return Some(now_unix);
    }
    let body = cleaned.strip_suffix(" ago")?.trim();
    let mut parts = body.split_whitespace();
    let count_str = parts.next()?;
    let unit = parts.next()?;
    let count: i64 = if count_str == "a" || count_str == "an" {
        1
    } else {
        count_str.parse().ok()?
    };
    let unit_secs: i64 = if unit.starts_with("second") {
        1
    } else if unit.starts_with("minute") {
        60
    } else if unit.starts_with("hour") {
        3_600
    } else if unit.starts_with("day") {
        86_400
    } else if unit.starts_with("week") {
        7 * 86_400
    } else if unit.starts_with("month") {
        30 * 86_400
    } else if unit.starts_with("year") {
        365 * 86_400
    } else {
        return None;
    };
    Some(now_unix.saturating_sub(count.saturating_mul(unit_secs)))
}

fn parse_duration_hms(raw: &str) -> Option<u64> {
    let parts: Vec<u64> = raw
        .trim()
        .split(':')
        .map(|p| p.trim().parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    match parts.as_slice() {
        [m, s] => Some(m.saturating_mul(60).saturating_add(*s)),
        [h, m, s] => Some(
            h.saturating_mul(3600)
                .saturating_add(m.saturating_mul(60))
                .saturating_add(*s),
        ),
        _ => None,
    }
}
