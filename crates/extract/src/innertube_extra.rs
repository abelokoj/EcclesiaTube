//! Extended YouTube InnerTube parsers for Live Chat / VOD Replay, Most-Replayed Heatmaps,
//! Channel Community Posts, Hashtag feeds, and Channel Extended Tabs (`Releases`, `Podcasts`,
//! `About`).

use ecclesia_tube_core::{
    ChannelId, CommunityPost, FeedKind, HeatmapBucket, LiveChatEntry, MediaError, PlaylistId,
    PlaylistSummary, VideoId, VideoSummary,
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
    collect_videos_recursive(&root, &mut seen, &mut videos);
    Ok(videos)
}

/// Parses playlist / release / podcast collection cards from a channel extended tab browse JSON.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `browse_json` is malformed.
pub fn parse_innertube_playlists_json(
    browse_json: &str,
) -> Result<Vec<PlaylistSummary>, MediaError> {
    let root: Value = serde_json::from_str(browse_json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube playlists json: {err}")))?;
    let mut playlists = Vec::new();
    let mut seen = std::collections::HashSet::new();
    collect_playlists_recursive(&root, &mut seen, &mut playlists);
    Ok(playlists)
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
            if let Some(post) = map.get("backstagePostRenderer")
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

fn collect_videos_recursive(
    val: &Value,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<VideoSummary>,
) {
    match val {
        Value::Object(map) => {
            for key in ["videoRenderer", "gridVideoRenderer", "compactVideoRenderer"] {
                if let Some(vr) = map.get(key)
                    && let Some(video) = map_video_renderer(vr)
                {
                    if seen.insert(video.id.as_str().to_owned()) {
                        out.push(video);
                    }
                    return;
                }
            }
            for v in map.values() {
                collect_videos_recursive(v, seen, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_videos_recursive(item, seen, out);
            }
        }
        _ => {}
    }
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
        .or_else(|| vr.get("longBylineText"));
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
        .and_then(|s| parse_duration_hms(&s));
    let view_count = vr
        .get("viewCountText")
        .or_else(|| vr.get("shortViewCountText"))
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

    Some(VideoSummary {
        id,
        title,
        channel_id,
        channel_name,
        duration_secs,
        view_count,
        published_unix: None,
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
    Some(PlaylistSummary {
        id,
        title,
        description: String::new(),
        item_count,
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    })
}

fn map_lockup_playlist(lv: &Value) -> Option<PlaylistSummary> {
    let content_type = lv.get("contentType").and_then(Value::as_str).unwrap_or("");
    if !content_type.contains("PLAYLIST") && !content_type.contains("PODCAST") {
        return None;
    }
    let raw_id = lv.get("contentId").and_then(Value::as_str)?;
    let id = PlaylistId::try_new(raw_id).ok()?;
    let title = lv
        .pointer("/metadata/lockupMetadataViewModel/title/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if title.trim().is_empty() {
        return None;
    }
    Some(PlaylistSummary {
        id,
        title,
        description: String::new(),
        item_count: 0,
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
