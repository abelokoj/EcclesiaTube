//! Pure-Rust `rustypipe` primary [`MediaSource`] implementation covering video metadata,
//! adaptive/progressive streams, channel tabs, filtered search, comments, playlists, and trending.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use ecclesia_tube_core::{
    AudioStream, CaptionTrack, ChannelDetails, ChannelId, ChannelSummary, Chapter, Comment,
    CommunityPost, FeedItem, FeedKind, HeatmapBucket, MediaError, MediaSource, PlaylistEntry,
    PlaylistId, PlaylistSummary, ProxySettings, SearchDateFilter, SearchDurationFilter,
    SearchFeatureFilter, SearchFilters, SearchResultItem, SearchResults, SearchSortOrder,
    SearchTypeFilter, StoryboardSpec, StreamManifest, VideoDetails, VideoId, VideoPlayability,
    VideoStream, VideoSummary,
};
use rustypipe::client::{ClientType, RustyPipe, RustyPipeBuilder};
use rustypipe::error::{Error as RpError, ExtractionError, UnavailabilityReason};
use rustypipe::model::paginator::ContinuationEndpoint;
use rustypipe::model::richtext::ToPlaintext;
use rustypipe::model::{self as rp, YouTubeItem};
use rustypipe::param::search_filter::{Feature, ItemType, Length, Order, SearchFilter, UploadDate};
use rustypipe::param::{ChannelVideoTab, Country};

use crate::ExtractError;
use crate::innertube_extra::{
    ChannelAboutDetails, ChannelExtendedTab, ChannelExternalLink, ChannelHomeData,
    ChannelPlaylistsPage, ChannelPostsPage, ChannelVideosPage, ExploreCategory, LiveChatMode,
    LiveChatPage, RemotePlaylistPage, extract_browse_endpoint_from_resolve_url,
    extract_live_chat_continuation, find_channel_tab_params, interleave_explore_videos,
    normalize_hashtag, parse_innertube_channel_home_json, parse_innertube_channel_videos_page_json,
    parse_innertube_community_posts_json, parse_innertube_heatmap_json,
    parse_innertube_live_chat_json, parse_innertube_playlists_page_json,
    parse_innertube_posts_page_json, parse_innertube_remote_playlist_page_json,
    parse_innertube_video_grid_json,
};
use crate::innertube_player::{
    DirectInnerTubePlayer, DirectPlayerResolution, details_from_direct_metadata,
    merge_direct_metadata_into_details,
};
use crate::proxy::{DEFAULT_HTTP_TIMEOUT, ProxyCredentials, build_reqwest_proxy, build_ureq_agent};

/// Configuration for [`RustyPipeClient`].
#[derive(Debug, Clone, Default)]
pub struct RustyPipeClientConfig {
    /// Optional cache directory for `rustypipe` client version/deobfuscator persistence.
    /// When `None`, in-memory ephemeral mode is used (no files written to working directory).
    pub cache_dir: Option<PathBuf>,
    /// Optional path to `rustypipe-botguard` executable for PO-token generation.
    pub botguard_bin: Option<PathBuf>,
    /// Request timeout for InnerTube calls.
    pub timeout: Option<Duration>,
    /// Optional outbound SOCKS5h/HTTP(S) proxy settings routed directly into `rustypipe`'s
    /// internal `reqwest::Client` and direct InnerTube player resolver.
    pub proxy: Option<ProxySettings>,
    /// Optional runtime proxy password held in memory only (never serialized).
    pub proxy_password: Option<String>,
}

/// Ordered fallback chain of InnerTube clients tried when resolving playable stream URLs.
const MULTI_CLIENT_ORDER_NO_BOTGUARD: [ClientType; 5] = [
    ClientType::Ios,
    ClientType::Android,
    ClientType::Tv,
    ClientType::Desktop,
    ClientType::Mobile,
];

/// Ordered fallback chain when a BotGuard PO-token provider is configured.
const MULTI_CLIENT_ORDER_WITH_BOTGUARD: [ClientType; 5] = [
    ClientType::Desktop,
    ClientType::Ios,
    ClientType::Android,
    ClientType::Tv,
    ClientType::Mobile,
];

/// Pure-Rust in-process `rustypipe` extractor implementing [`MediaSource`], paired with a
/// direct unrestricted InnerTube player (`VISIONOS` + `IOS_PRODUCER`) for full 0%..100% HTTP 206
/// seeking without PO-token 60-second cutoffs.
pub struct RustyPipeClient {
    client: RustyPipe,
    direct_player: DirectInnerTubePlayer,
    runtime: Arc<tokio::runtime::Runtime>,
    has_botguard: bool,
    preferred_client: Arc<AtomicU8>,
    warmed_up: AtomicBool,
}

impl fmt::Debug for RustyPipeClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RustyPipeClient").finish_non_exhaustive()
    }
}

impl RustyPipeClient {
    /// Builds a new [`RustyPipeClient`] with configured cache storage, proxy routing, direct
    /// unrestricted stream resolver, and dedicated async worker runtime.
    ///
    /// # Errors
    /// Returns [`ExtractError::RustyPipe`] if client, proxy, or async runtime creation fails.
    pub fn new(config: &RustyPipeClientConfig) -> Result<Self, ExtractError> {
        let timeout = config.timeout.unwrap_or(DEFAULT_HTTP_TIMEOUT);
        let creds = config
            .proxy_password
            .as_ref()
            .map(|p| ProxyCredentials::new(Some(p.clone())));
        let http_agent = build_ureq_agent(config.proxy.as_ref(), creds.as_ref(), timeout)?;
        Self::new_with_http_agent(config, http_agent)
    }

    pub(crate) fn new_with_http_agent(
        config: &RustyPipeClientConfig,
        http_agent: ureq::Agent,
    ) -> Result<Self, ExtractError> {
        let client = build_rustypipe_with_config(config)?;
        let direct_player = DirectInnerTubePlayer::new(http_agent);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("ecclesiatube-rp")
            .build()
            .map_err(|err| ExtractError::RustyPipe(format!("tokio runtime error: {err}")))?;
        Ok(Self {
            client,
            direct_player,
            runtime: Arc::new(runtime),
            has_botguard: config.botguard_bin.is_some(),
            preferred_client: Arc::new(AtomicU8::new(0)),
            warmed_up: AtomicBool::new(false),
        })
    }

    /// Idempotently pre-warms `visitor_data` for `rustypipe` and the direct `VISIONOS` /
    /// `IOS_PRODUCER` stream resolver on background tasks so the first Search or Watch call skips
    /// cold connection and visitor-ID setup.
    pub fn warmup(&self) {
        if self.warmed_up.swap(true, Ordering::AcqRel) {
            return;
        }
        let query = self.client.query();
        self.runtime.spawn(async move {
            let _ = query.get_visitor_data(false).await;
        });
        let direct = self.direct_player.clone();
        self.runtime.spawn_blocking(move || {
            direct.warmup();
        });
    }

    /// Spawns a non-blocking stream resolution on the internal tokio runtime, invoking
    /// `on_complete` once finished.
    pub(crate) fn spawn_resolve_streams<F>(&self, video_id: VideoId, on_complete: F)
    where
        F: FnOnce(Option<StreamManifest>) + Send + 'static,
    {
        let client_order = self.player_client_order();
        let query = self.client.query();
        let direct = self.direct_player.clone();
        let preferred = Arc::clone(&self.preferred_client);
        self.runtime.spawn(async move {
            let vid_direct = video_id.clone();
            let direct_res =
                tokio::task::spawn_blocking(move || direct.resolve_player(&vid_direct)).await;
            if let Ok(Ok(resolved)) = direct_res
                && has_playable_streams(&resolved.manifest)
            {
                on_complete(Some(resolved.manifest));
                return;
            }

            let result = fetch_player_multi_client(&query, video_id.as_str(), &client_order).await;
            let manifest = match result {
                Ok(player) => {
                    if player_has_streams(&player) {
                        record_preferred_client(&preferred, player.client_type);
                    }
                    let ua = query.user_agent(player.client_type).into_owned();
                    Some(map_video_player_with_user_agent(
                        player,
                        &video_id,
                        Some(ua),
                    ))
                }
                Err(_) => None,
            };
            on_complete(manifest);
        });
    }

    /// Fetches both [`VideoDetails`] and unrestricted [`StreamManifest`] concurrently in one
    /// round-trip, merging duration, verified thumbnail URLs, and playability state across both
    /// responses.
    ///
    /// # Errors
    /// Returns [`MediaError`] only if both metadata and stream resolution fail.
    pub fn fetch_video_bundle(
        &self,
        video_id: &VideoId,
    ) -> Result<(VideoDetails, StreamManifest), MediaError> {
        let client_order = self.player_client_order();
        let vid_for_details = video_id.as_str().to_owned();
        let vid_for_player = video_id.clone();
        let details_query = self.client.query();
        let player_query = self.client.query();
        let direct = self.direct_player.clone();

        enum ResolvedPlayer {
            Direct(DirectPlayerResolution),
            RustyPipe(rp::VideoPlayer),
        }

        let (details_res, player_res) = self.runtime.block_on(async move {
            let details_handle =
                tokio::spawn(async move { details_query.video_details(vid_for_details).await });
            let player_handle = tokio::spawn(async move {
                let vid_direct = vid_for_player.clone();
                if let Ok(Ok(resolved)) =
                    tokio::task::spawn_blocking(move || direct.resolve_player(&vid_direct)).await
                    && has_playable_streams(&resolved.manifest)
                {
                    return Ok::<_, RpError>(ResolvedPlayer::Direct(resolved));
                }
                fetch_player_multi_client(&player_query, vid_for_player.as_str(), &client_order)
                    .await
                    .map(ResolvedPlayer::RustyPipe)
            });
            let d = match details_handle.await {
                Ok(res) => res,
                Err(err) => Err(RpError::Other(format!("details task failed: {err}").into())),
            };
            let p = match player_handle.await {
                Ok(res) => res,
                Err(err) => Err(RpError::Other(format!("player task failed: {err}").into())),
            };
            (d, p)
        });

        match (details_res, player_res) {
            (Ok(rp_details), Ok(ResolvedPlayer::Direct(resolved))) => {
                let mut details = map_video_details(rp_details, video_id)?;
                merge_direct_metadata_into_details(&mut details, &resolved.metadata);
                Ok((details, resolved.manifest))
            }
            (Ok(rp_details), Ok(ResolvedPlayer::RustyPipe(rp_player))) => {
                if player_has_streams(&rp_player) {
                    record_preferred_client(&self.preferred_client, rp_player.client_type);
                }
                let mut details = map_video_details(rp_details, video_id)?;
                merge_player_into_details(&mut details, &rp_player);
                let stream_ua = self
                    .client
                    .query()
                    .user_agent(rp_player.client_type)
                    .into_owned();
                let manifest =
                    map_video_player_with_user_agent(rp_player, video_id, Some(stream_ua));
                Ok((details, manifest))
            }
            (Ok(rp_details), Err(player_err)) => {
                let mut details = map_video_details(rp_details, video_id)?;
                if let RpError::Extraction(ExtractionError::Unavailable { reason, ref msg }) =
                    player_err
                {
                    details.playability = map_unavailability_to_playability(reason, msg);
                }
                let empty_manifest = StreamManifest {
                    video_id: video_id.clone(),
                    video_streams: Vec::new(),
                    audio_streams: Vec::new(),
                    hls_manifest_url: None,
                    captions: Vec::new(),
                    storyboard: None,
                    expires_at_unix: None,
                    stream_user_agent: None,
                };
                Ok((details, empty_manifest))
            }
            (Err(_), Ok(ResolvedPlayer::Direct(resolved))) => {
                let details = details_from_direct_metadata(&resolved.metadata, video_id)?;
                Ok((details, resolved.manifest))
            }
            (Err(_), Ok(ResolvedPlayer::RustyPipe(rp_player))) => {
                if player_has_streams(&rp_player) {
                    record_preferred_client(&self.preferred_client, rp_player.client_type);
                }
                let details = details_from_player(&rp_player, video_id)?;
                let stream_ua = self
                    .client
                    .query()
                    .user_agent(rp_player.client_type)
                    .into_owned();
                let manifest =
                    map_video_player_with_user_agent(rp_player, video_id, Some(stream_ua));
                Ok((details, manifest))
            }
            (Err(details_err), Err(_)) => Err(map_rustypipe_error(details_err)),
        }
    }

    /// Fetches live search autocomplete suggestions for `query_text`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parse failure.
    pub fn search_suggestions(&self, query_text: &str) -> Result<Vec<String>, MediaError> {
        self.runtime
            .block_on(async { self.client.query().search_suggestion(query_text).await })
            .map_err(map_rustypipe_error)
    }

    fn player_client_order(&self) -> [ClientType; 5] {
        let base = if self.has_botguard {
            MULTI_CLIENT_ORDER_WITH_BOTGUARD
        } else {
            MULTI_CLIENT_ORDER_NO_BOTGUARD
        };
        let preferred = decode_client_type(self.preferred_client.load(Ordering::Relaxed));
        prioritize_client_order(base, preferred)
    }

    /// Fetches regional discovery videos across live InnerTube destination hubs for `category`
    /// and `region` (with concurrent hub fetches for [`ExploreCategory::All`] and a view-sorted
    /// fallback search if every hub fails).
    ///
    /// # Errors
    /// Returns [`MediaError`] if every regional hub and fallback search fails.
    pub fn fetch_explore(
        &self,
        category: ExploreCategory,
        region: Option<&str>,
        popular: bool,
    ) -> Result<Vec<VideoSummary>, MediaError> {
        let country = parse_rustypipe_country(region);
        let browse_ids = category.destination_browse_ids();

        let (lists, last_err) = self.runtime.block_on(async move {
            let mut handles = Vec::with_capacity(browse_ids.len());
            for &browse_id in browse_ids {
                let query = self.client.query().country(country);
                handles.push(tokio::spawn(async move {
                    let body = serde_json::json!({ "browseId": browse_id });
                    let raw = query
                        .raw(ClientType::Desktop, "browse", &body)
                        .await
                        .map_err(map_rustypipe_error)?;
                    parse_innertube_video_grid_json(&raw)
                }));
            }
            let mut lists = Vec::with_capacity(handles.len());
            let mut last_err = None;
            for handle in handles {
                match handle.await {
                    Ok(Ok(videos)) if !videos.is_empty() => lists.push(videos),
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => last_err = Some(err),
                    Err(err) => {
                        last_err = Some(MediaError::Network(format!(
                            "explore hub task failed: {err}"
                        )));
                    }
                }
            }
            (lists, last_err)
        });

        let merged = interleave_explore_videos(lists, popular);
        if !merged.is_empty() {
            return Ok(merged);
        }

        // Resilient fallback if all regional destination hubs return empty or error.
        let fallback_filters = SearchFilters {
            kind: SearchTypeFilter::Video,
            date: SearchDateFilter::ThisWeek,
            sort: if popular {
                SearchSortOrder::ViewCount
            } else {
                SearchSortOrder::Relevance
            },
            ..SearchFilters::default()
        };
        if let Ok(results) = self.search(category.fallback_search_query(), &fallback_filters, None)
        {
            let fallback_videos: Vec<VideoSummary> = results
                .items
                .into_iter()
                .filter_map(|item| match item {
                    SearchResultItem::Video(v) => Some(v),
                    _ => None,
                })
                .collect();
            if !fallback_videos.is_empty() {
                return Ok(fallback_videos);
            }
        }

        Err(last_err.unwrap_or_else(|| {
            MediaError::BackendUnavailable("no regional discovery videos returned".to_owned())
        }))
    }

    /// Fetches regional trending discovery videos via live InnerTube destination hubs.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_trending(&self) -> Result<Vec<VideoSummary>, MediaError> {
        self.fetch_explore(ExploreCategory::All, None, false)
    }

    /// Fetches all public playlists belonging to `channel_id` (first page).
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_channel_playlists(
        &self,
        channel_id: &ChannelId,
    ) -> Result<Vec<PlaylistSummary>, MediaError> {
        Ok(self.fetch_channel_playlists_page(channel_id, None)?.items)
    }

    /// Fetches one paginated page of public playlists belonging to `channel_id`, parsing 2026
    /// InnerTube `lockupViewModel` collections and returning the next continuation token.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_channel_playlists_page(
        &self,
        channel_id: &ChannelId,
        continuation: Option<&str>,
    ) -> Result<ChannelPlaylistsPage, MediaError> {
        const DEFAULT_PLAYLISTS_PARAMS: &str = "EglwbGF5bGlzdHPyBgoKCEIGCgIQaCIA";

        let raw_page = self.runtime.block_on(async {
            let query = self.client.query();
            if let Some(tok) = continuation.map(str::trim).filter(|s| !s.is_empty()) {
                let body = serde_json::json!({ "continuation": tok });
                let raw = query
                    .raw(ClientType::Desktop, "browse", &body)
                    .await
                    .map_err(map_rustypipe_error)?;
                return parse_innertube_playlists_page_json(&raw);
            }

            let direct_body = serde_json::json!({
                "browseId": channel_id.as_str(),
                "params": DEFAULT_PLAYLISTS_PARAMS,
            });
            if let Ok(raw) = query.raw(ClientType::Desktop, "browse", &direct_body).await
                && let Ok(page) = parse_innertube_playlists_page_json(&raw)
                && !page.items.is_empty()
            {
                return Ok(page);
            }

            let home_body = serde_json::json!({ "browseId": channel_id.as_str() });
            if let Ok(home) = query.raw(ClientType::Desktop, "browse", &home_body).await
                && let Some(params) =
                    find_channel_tab_params(&home, &["Playlists"], &["/playlists"])
            {
                let tab_body = serde_json::json!({
                    "browseId": channel_id.as_str(),
                    "params": params,
                });
                let raw = query
                    .raw(ClientType::Desktop, "browse", &tab_body)
                    .await
                    .map_err(map_rustypipe_error)?;
                return parse_innertube_playlists_page_json(&raw);
            }

            Ok(ChannelPlaylistsPage::default())
        });

        if let Ok(page) = raw_page
            && (!page.items.is_empty() || continuation.is_some())
        {
            return Ok(page);
        }

        let channel = self
            .runtime
            .block_on(async {
                self.client
                    .query()
                    .channel_playlists(channel_id.as_str())
                    .await
            })
            .map_err(map_rustypipe_error)?;
        Ok(ChannelPlaylistsPage {
            items: channel
                .content
                .items
                .into_iter()
                .filter_map(map_playlist_item)
                .collect(),
            continuation: channel.content.ctoken,
        })
    }

    /// Fetches featured videos, shorts, and playlists from a channel's `Home` tab.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_channel_home(
        &self,
        channel_id: &ChannelId,
        channel_name_hint: Option<&str>,
    ) -> Result<ChannelHomeData, MediaError> {
        const DEFAULT_HOME_PARAMS: &str = "EghmZWF0dXJlZPIGBAoCMgA%3D";
        self.runtime.block_on(async {
            let query = self.client.query();
            let featured_body = serde_json::json!({
                "browseId": channel_id.as_str(),
                "params": DEFAULT_HOME_PARAMS,
            });
            let raw = match query
                .raw(ClientType::Desktop, "browse", &featured_body)
                .await
            {
                Ok(r) => r,
                Err(_) => {
                    let plain_body = serde_json::json!({ "browseId": channel_id.as_str() });
                    query
                        .raw(ClientType::Desktop, "browse", &plain_body)
                        .await
                        .map_err(map_rustypipe_error)?
                }
            };
            let resolved_name = channel_name_hint
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| extract_channel_title_from_browse(&raw))
                .unwrap_or_default();
            parse_innertube_channel_home_json(&raw, channel_id, &resolved_name)
        })
    }

    /// Fetches one paginated page of a channel's `Videos`, `Shorts`, or `Live` tab using live
    /// 2026 InnerTube schemas (`lockupViewModel`, `shortsLockupViewModel`, and legacy renderers)
    /// with continuation support for loading every video published by the creator.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_channel_tab_page(
        &self,
        channel_id: &ChannelId,
        channel_name_hint: Option<&str>,
        kind: FeedKind,
        continuation: Option<&str>,
    ) -> Result<ChannelVideosPage, MediaError> {
        const DEFAULT_VIDEOS_PARAMS: &str = "EgZ2aWRlb3PyBgQKAjoA";
        const DEFAULT_SHORTS_PARAMS: &str = "EgZzaG9ydHPyBgUKA5oBAA%3D%3D";
        const DEFAULT_LIVE_PARAMS: &str = "EgdzdHJlYW1z8gYECgJ6AA%3D%3D";

        if kind == FeedKind::Posts {
            let posts_page = self.fetch_channel_posts_page(channel_id, continuation)?;
            let items = posts_page
                .items
                .into_iter()
                .filter_map(|post| {
                    let mut video = post.attached_video?;
                    video.kind = FeedKind::Posts;
                    Some(FeedItem {
                        video,
                        feed_kind: FeedKind::Posts,
                    })
                })
                .collect();
            return Ok(ChannelVideosPage {
                items,
                continuation: posts_page.continuation,
            });
        }

        let (default_params, tab_titles, tab_suffixes, rp_tab): (
            &str,
            &[&str],
            &[&str],
            ChannelVideoTab,
        ) = match kind {
            FeedKind::Videos => (
                DEFAULT_VIDEOS_PARAMS,
                &["Videos"],
                &["/videos"],
                ChannelVideoTab::Videos,
            ),
            FeedKind::Shorts => (
                DEFAULT_SHORTS_PARAMS,
                &["Shorts"],
                &["/shorts"],
                ChannelVideoTab::Shorts,
            ),
            FeedKind::Live => (
                DEFAULT_LIVE_PARAMS,
                &["Live"],
                &["/streams", "/live"],
                ChannelVideoTab::Live,
            ),
            FeedKind::Posts => unreachable!(),
        };

        let hint = channel_name_hint.map(str::trim).unwrap_or("");
        let raw_page = self.runtime.block_on(async {
            let query = self.client.query();
            if let Some(tok) = continuation.map(str::trim).filter(|s| !s.is_empty()) {
                let body = serde_json::json!({ "continuation": tok });
                let raw = query
                    .raw(ClientType::Desktop, "browse", &body)
                    .await
                    .map_err(map_rustypipe_error)?;
                return parse_innertube_channel_videos_page_json(&raw, channel_id, hint, kind);
            }

            let direct_body = serde_json::json!({
                "browseId": channel_id.as_str(),
                "params": default_params,
            });
            if let Ok(raw) = query.raw(ClientType::Desktop, "browse", &direct_body).await {
                let resolved_name = if !hint.is_empty() {
                    hint.to_owned()
                } else {
                    extract_channel_title_from_browse(&raw).unwrap_or_default()
                };
                if let Ok(page) =
                    parse_innertube_channel_videos_page_json(&raw, channel_id, &resolved_name, kind)
                    && !page.items.is_empty()
                {
                    return Ok(page);
                }
            }

            let home_body = serde_json::json!({ "browseId": channel_id.as_str() });
            if let Ok(home) = query.raw(ClientType::Desktop, "browse", &home_body).await
                && let Some(params) = find_channel_tab_params(&home, tab_titles, tab_suffixes)
            {
                let tab_body = serde_json::json!({
                    "browseId": channel_id.as_str(),
                    "params": params,
                });
                let raw = query
                    .raw(ClientType::Desktop, "browse", &tab_body)
                    .await
                    .map_err(map_rustypipe_error)?;
                let resolved_name = if !hint.is_empty() {
                    hint.to_owned()
                } else {
                    extract_channel_title_from_browse(&raw)
                        .or_else(|| extract_channel_title_from_browse(&home))
                        .unwrap_or_default()
                };
                return parse_innertube_channel_videos_page_json(
                    &raw,
                    channel_id,
                    &resolved_name,
                    kind,
                );
            }

            Ok(ChannelVideosPage::default())
        });

        if let Ok(page) = raw_page
            && (!page.items.is_empty() || continuation.is_some())
        {
            return Ok(page);
        }

        let channel = self
            .runtime
            .block_on(async {
                self.client
                    .query()
                    .channel_videos_tab(channel_id.as_str(), rp_tab)
                    .await
            })
            .map_err(map_rustypipe_error)?;

        let fallback = (channel_id.clone(), channel.name);
        let items = channel
            .content
            .items
            .into_iter()
            .filter_map(|item| {
                let mut video = map_video_item(item, Some(&fallback))?;
                video.kind = kind;
                Some(FeedItem {
                    video,
                    feed_kind: kind,
                })
            })
            .collect();
        Ok(ChannelVideosPage {
            items,
            continuation: channel.content.ctoken,
        })
    }

    /// Searches inside a specific channel's uploads.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn search_channel(
        &self,
        channel_id: &ChannelId,
        query_text: &str,
    ) -> Result<Vec<VideoSummary>, MediaError> {
        let channel = self
            .runtime
            .block_on(async {
                self.client
                    .query()
                    .channel_search(channel_id.as_str(), query_text)
                    .await
            })
            .map_err(map_rustypipe_error)?;
        let fallback = (channel_id.clone(), channel.name);
        Ok(channel
            .content
            .items
            .into_iter()
            .filter_map(|item| map_video_item(item, Some(&fallback)))
            .collect())
    }

    /// Fetches nested reply comments using the reply continuation token.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_comment_replies(
        &self,
        reply_continuation: &str,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError> {
        self.runtime.block_on(async {
            let query = self.client.query();
            match fetch_comments_innertube_raw(&query, "", Some(reply_continuation)).await {
                Ok((comments, next)) if !comments.is_empty() => Ok((comments, next)),
                raw_res => match query.video_comments(reply_continuation, None).await {
                    Ok(paginator) => {
                        let comments = paginator.items.into_iter().map(map_comment).collect();
                        Ok((comments, paginator.ctoken))
                    }
                    Err(rp_err) => raw_res.map_err(|_| map_rustypipe_error(rp_err)),
                },
            }
        })
    }

    /// Fetches active live chat messages or archived VOD live-chat replay entries for `video_id`.
    ///
    /// Pass `continuation = None` for the initial page (discovered automatically from `/next`), or
    /// supply the previous [`LiveChatPage::continuation`] token with its [`LiveChatMode`] to load
    /// subsequent chat messages.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or JSON parsing failure.
    pub fn fetch_live_chat(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
        mode_hint: LiveChatMode,
    ) -> Result<LiveChatPage, MediaError> {
        self.runtime.block_on(async {
            let query = self.client.query();
            let (token, mode) =
                if let Some(tok) = continuation.map(str::trim).filter(|s| !s.is_empty()) {
                    (tok.to_owned(), mode_hint)
                } else {
                    let next_body = serde_json::json!({
                        "videoId": video_id.as_str(),
                        "contentCheckOk": true,
                        "racyCheckOk": true,
                    });
                    let raw_next = query
                        .raw(ClientType::Desktop, "next", &next_body)
                        .await
                        .map_err(map_rustypipe_error)?;
                    let Some((tok, discovered_mode)) = extract_live_chat_continuation(&raw_next)?
                    else {
                        return Ok(LiveChatPage::default());
                    };
                    (tok, discovered_mode)
                };

            let endpoint = match mode {
                LiveChatMode::Live => "live_chat/get_live_chat",
                LiveChatMode::Replay => "live_chat/get_live_chat_replay",
            };
            let body = serde_json::json!({ "continuation": token });
            let raw_chat = query
                .raw(ClientType::Desktop, endpoint, &body)
                .await
                .map_err(map_rustypipe_error)?;
            parse_innertube_live_chat_json(&raw_chat, mode)
        })
    }

    /// Fetches Most-Replayed seekbar heatmap intensity buckets for `video_id`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or JSON parsing failure.
    pub fn fetch_video_heatmap(
        &self,
        video_id: &VideoId,
    ) -> Result<Vec<HeatmapBucket>, MediaError> {
        self.runtime.block_on(async {
            let body = serde_json::json!({
                "videoId": video_id.as_str(),
                "contentCheckOk": true,
                "racyCheckOk": true,
            });
            let raw_next = self
                .client
                .query()
                .raw(ClientType::Desktop, "next", &body)
                .await
                .map_err(map_rustypipe_error)?;
            parse_innertube_heatmap_json(&raw_next)
        })
    }

    /// Fetches public community posts from `channel_id`'s Posts/Community tab (first page).
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or JSON parsing failure.
    pub fn fetch_channel_posts(
        &self,
        channel_id: &ChannelId,
    ) -> Result<Vec<CommunityPost>, MediaError> {
        Ok(self.fetch_channel_posts_page(channel_id, None)?.items)
    }

    /// Fetches one paginated page of public community posts from `channel_id`'s Posts tab.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or JSON parsing failure.
    pub fn fetch_channel_posts_page(
        &self,
        channel_id: &ChannelId,
        continuation: Option<&str>,
    ) -> Result<ChannelPostsPage, MediaError> {
        const DEFAULT_POSTS_PARAMS: &str = "EgVwb3N0c_IGBAoCSgA%3D";
        self.runtime.block_on(async {
            let query = self.client.query();
            if let Some(tok) = continuation.map(str::trim).filter(|s| !s.is_empty()) {
                let body = serde_json::json!({ "continuation": tok });
                let raw = query
                    .raw(ClientType::Desktop, "browse", &body)
                    .await
                    .map_err(map_rustypipe_error)?;
                return parse_innertube_posts_page_json(&raw, Some(channel_id));
            }

            let direct_body = serde_json::json!({
                "browseId": channel_id.as_str(),
                "params": DEFAULT_POSTS_PARAMS,
            });
            if let Ok(raw) = query.raw(ClientType::Desktop, "browse", &direct_body).await
                && let Ok(page) = parse_innertube_posts_page_json(&raw, Some(channel_id))
                && !page.items.is_empty()
            {
                return Ok(page);
            }

            let home_body = serde_json::json!({ "browseId": channel_id.as_str() });
            let Some(params) = query
                .raw(ClientType::Desktop, "browse", &home_body)
                .await
                .ok()
                .and_then(|home| {
                    find_channel_tab_params(
                        &home,
                        &["Posts", "Community"],
                        &["/posts", "/community"],
                    )
                })
            else {
                return Ok(ChannelPostsPage::default());
            };

            let posts_body = serde_json::json!({
                "browseId": channel_id.as_str(),
                "params": params,
            });
            let raw = query
                .raw(ClientType::Desktop, "browse", &posts_body)
                .await
                .map_err(map_rustypipe_error)?;
            parse_innertube_posts_page_json(&raw, Some(channel_id))
        })
    }

    /// Fetches a single community post by `post_id` via InnerTube `navigation/resolve_url` +
    /// `browse`.
    ///
    /// # Errors
    /// Returns [`MediaError::NotFound`] if the post cannot be resolved, or [`MediaError`] on
    /// transport/parse failure.
    pub fn fetch_community_post(&self, post_id: &str) -> Result<CommunityPost, MediaError> {
        let trimmed = post_id.trim();
        if trimmed.is_empty() {
            return Err(MediaError::NotFound("post_id must not be empty".to_owned()));
        }
        self.runtime.block_on(async {
            let query = self.client.query();
            let resolve_body = serde_json::json!({
                "url": format!("https://www.youtube.com/post/{trimmed}"),
            });
            let resolved = query
                .raw(ClientType::Desktop, "navigation/resolve_url", &resolve_body)
                .await
                .map_err(map_rustypipe_error)?;
            let Some((browse_id, params)) = extract_browse_endpoint_from_resolve_url(&resolved)?
            else {
                return Err(MediaError::NotFound(format!(
                    "community post {trimmed} not found"
                )));
            };
            let browse_body = match params {
                Some(p) => serde_json::json!({ "browseId": browse_id, "params": p }),
                None => serde_json::json!({ "browseId": browse_id }),
            };
            let raw = query
                .raw(ClientType::Desktop, "browse", &browse_body)
                .await
                .map_err(map_rustypipe_error)?;
            let posts = parse_innertube_community_posts_json(&raw, None)?;
            posts
                .into_iter()
                .find(|p| p.post_id == trimmed)
                .ok_or_else(|| MediaError::NotFound(format!("community post {trimmed} not found")))
        })
    }

    /// Fetches videos tagged with `hashtag` via InnerTube hashtag browse resolution (falling back
    /// to `#hashtag` search if browse resolution yields no entries).
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_hashtag_videos(&self, hashtag: &str) -> Result<Vec<VideoSummary>, MediaError> {
        let tag = normalize_hashtag(hashtag);
        if tag.is_empty() {
            return Ok(Vec::new());
        }
        let browse_res = self.runtime.block_on(async {
            let query = self.client.query();
            let resolve_body = serde_json::json!({
                "url": format!("https://www.youtube.com/hashtag/{tag}"),
            });
            let resolved = query
                .raw(ClientType::Desktop, "navigation/resolve_url", &resolve_body)
                .await
                .map_err(map_rustypipe_error)?;
            let Some((browse_id, params)) = extract_browse_endpoint_from_resolve_url(&resolved)?
            else {
                return Ok::<Vec<VideoSummary>, MediaError>(Vec::new());
            };
            let browse_body = match params {
                Some(p) => serde_json::json!({ "browseId": browse_id, "params": p }),
                None => serde_json::json!({ "browseId": browse_id }),
            };
            let raw = query
                .raw(ClientType::Desktop, "browse", &browse_body)
                .await
                .map_err(map_rustypipe_error)?;
            parse_innertube_video_grid_json(&raw)
        });

        match browse_res {
            Ok(videos) if !videos.is_empty() => Ok(videos),
            _ => {
                let search_query = format!("#{tag}");
                let filters = SearchFilters {
                    kind: SearchTypeFilter::Video,
                    ..SearchFilters::default()
                };
                let results = self.search(&search_query, &filters, None)?;
                Ok(results
                    .items
                    .into_iter()
                    .filter_map(|item| match item {
                        SearchResultItem::Video(v) => Some(v),
                        _ => None,
                    })
                    .collect())
            }
        }
    }

    /// Fetches playlist collections from a channel's extended tab (`Releases` or `Podcasts`).
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parse failure.
    pub fn fetch_channel_extended_tab(
        &self,
        channel_id: &ChannelId,
        tab: ChannelExtendedTab,
    ) -> Result<Vec<PlaylistSummary>, MediaError> {
        Ok(self
            .fetch_channel_extended_tab_page(channel_id, tab, None)?
            .items)
    }

    /// Fetches one paginated page of playlist collections from a channel's `Releases` or
    /// `Podcasts` tab with continuation support.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parse failure.
    pub fn fetch_channel_extended_tab_page(
        &self,
        channel_id: &ChannelId,
        tab: ChannelExtendedTab,
        continuation: Option<&str>,
    ) -> Result<ChannelPlaylistsPage, MediaError> {
        let (titles, suffixes): (&[&str], &[&str]) = match tab {
            ChannelExtendedTab::Releases => (&["Releases"], &["/releases"]),
            ChannelExtendedTab::Podcasts => (&["Podcasts"], &["/podcasts"]),
        };
        self.runtime.block_on(async {
            let query = self.client.query();
            if let Some(tok) = continuation.map(str::trim).filter(|s| !s.is_empty()) {
                let body = serde_json::json!({ "continuation": tok });
                let raw = query
                    .raw(ClientType::Desktop, "browse", &body)
                    .await
                    .map_err(map_rustypipe_error)?;
                return parse_innertube_playlists_page_json(&raw);
            }

            let home_body = serde_json::json!({ "browseId": channel_id.as_str() });
            let home = query
                .raw(ClientType::Desktop, "browse", &home_body)
                .await
                .map_err(map_rustypipe_error)?;
            let Some(params) = find_channel_tab_params(&home, titles, suffixes) else {
                return Ok(ChannelPlaylistsPage::default());
            };
            let tab_body = serde_json::json!({
                "browseId": channel_id.as_str(),
                "params": params,
            });
            let raw = query
                .raw(ClientType::Desktop, "browse", &tab_body)
                .await
                .map_err(map_rustypipe_error)?;
            parse_innertube_playlists_page_json(&raw)
        })
    }

    /// Fetches one paginated page of a remote public playlist (`VL<playlistId>`) supporting
    /// both 2026 `lockupViewModel` and legacy `playlistVideoRenderer` schemas.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parse failure.
    pub fn fetch_playlist_page(
        &self,
        playlist_id: &PlaylistId,
        continuation: Option<&str>,
        start_index: usize,
    ) -> Result<RemotePlaylistPage, MediaError> {
        self.runtime.block_on(async {
            let query = self.client.query();
            let body = if let Some(tok) = continuation.map(str::trim).filter(|s| !s.is_empty()) {
                serde_json::json!({ "continuation": tok })
            } else {
                let raw_id = playlist_id.as_str();
                let browse_id = if raw_id.starts_with("VL") {
                    raw_id.to_owned()
                } else {
                    format!("VL{raw_id}")
                };
                serde_json::json!({ "browseId": browse_id })
            };
            let raw = query
                .raw(ClientType::Desktop, "browse", &body)
                .await
                .map_err(map_rustypipe_error)?;
            parse_innertube_remote_playlist_page_json(&raw, playlist_id, start_index)
        })
    }

    /// Fetches extended About metadata for `channel_id` (joined date, country, total views,
    /// video count, subscriber count, description, and external links).
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or extraction failure.
    pub fn fetch_channel_about(
        &self,
        channel_id: &ChannelId,
    ) -> Result<ChannelAboutDetails, MediaError> {
        let info = self
            .runtime
            .block_on(async { self.client.query().channel_info(channel_id.as_str()).await })
            .map_err(map_rustypipe_error)?;
        let id = ChannelId::try_new(&info.id).unwrap_or_else(|_| channel_id.clone());
        Ok(ChannelAboutDetails {
            channel_id: id,
            description: info.description,
            joined_date: info.create_date.map(|d| d.to_string()),
            country: info.country.map(|c| c.to_string()),
            total_views: info.view_count,
            video_count: info.video_count,
            subscriber_count: info.subscriber_count,
            links: info
                .links
                .into_iter()
                .map(|(title, url)| ChannelExternalLink { title, url })
                .collect(),
        })
    }
}

/// Returns the default persistent cache directory for `rustypipe` client version and
/// deobfuscator persistence so cold starts skip redundant upstream script downloads.
#[must_use]
pub fn default_rustypipe_cache_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local)
                .join("EcclesiaTube")
                .join("cache")
                .join("rustypipe");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Caches")
                .join("EcclesiaTube")
                .join("rustypipe");
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
            return PathBuf::from(xdg).join("ecclesia-tube").join("rustypipe");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".cache")
                .join("ecclesia-tube")
                .join("rustypipe");
        }
    }
    std::env::temp_dir().join("ecclesia-tube-rustypipe-cache")
}

/// Builds a configured default `rustypipe` client instance without writing files into the current
/// working directory.
///
/// # Errors
/// Returns [`ExtractError::RustyPipe`] if the client builder fails.
pub fn build_rustypipe_client() -> Result<RustyPipe, ExtractError> {
    build_rustypipe_with_config(&RustyPipeClientConfig::default())
}

fn build_rustypipe_with_config(config: &RustyPipeClientConfig) -> Result<RustyPipe, ExtractError> {
    let mut builder: RustyPipeBuilder = RustyPipe::builder().no_reporter();
    match &config.cache_dir {
        Some(dir) => match std::fs::create_dir_all(dir) {
            Ok(()) => {
                builder = builder.storage_dir(dir);
            }
            Err(err) => {
                log::debug!(
                    "unable to prepare rustypipe cache directory {}: {err}; falling back to ephemeral storage",
                    dir.display()
                );
                builder = builder.no_storage();
            }
        },
        None => {
            builder = builder.no_storage();
        }
    }
    if let Some(ref bg_bin) = config.botguard_bin {
        builder = builder.botguard_bin(bg_bin).po_token_cache();
    } else {
        builder = builder.no_botguard();
    }
    if let Some(timeout) = config.timeout {
        builder = builder.timeout(timeout);
    }
    if let Some(ref proxy_cfg) = config.proxy
        && proxy_cfg.enabled
    {
        let creds = config
            .proxy_password
            .as_ref()
            .map(|p| ProxyCredentials::new(Some(p.clone())));
        if let Some(rq_proxy) = build_reqwest_proxy(proxy_cfg, creds.as_ref())? {
            let client_builder = reqwest::Client::builder().proxy(rq_proxy);
            return builder
                .build_with_client(client_builder)
                .map_err(|err| ExtractError::RustyPipe(err.to_string()));
        }
    }
    builder
        .build()
        .map_err(|err| ExtractError::RustyPipe(err.to_string()))
}

impl MediaSource for RustyPipeClient {
    fn source_name(&self) -> &'static str {
        "rustypipe"
    }

    fn fetch_video_details(&self, video_id: &VideoId) -> Result<VideoDetails, MediaError> {
        let details = self
            .runtime
            .block_on(async { self.client.query().video_details(video_id.as_str()).await })
            .map_err(map_rustypipe_error)?;
        map_video_details(details, video_id)
    }

    fn resolve_streams(&self, video_id: &VideoId) -> Result<StreamManifest, MediaError> {
        if let Ok(resolved) = self.direct_player.resolve_player(video_id)
            && has_playable_streams(&resolved.manifest)
        {
            return Ok(resolved.manifest);
        }

        let client_order = self.player_client_order();
        let player = self
            .runtime
            .block_on(async {
                let query = self.client.query();
                fetch_player_multi_client(&query, video_id.as_str(), &client_order).await
            })
            .map_err(map_rustypipe_error)?;
        if player_has_streams(&player) {
            record_preferred_client(&self.preferred_client, player.client_type);
        }
        let stream_ua = self
            .client
            .query()
            .user_agent(player.client_type)
            .into_owned();
        Ok(map_video_player_with_user_agent(
            player,
            video_id,
            Some(stream_ua),
        ))
    }

    fn fetch_channel_details(&self, channel_id: &ChannelId) -> Result<ChannelDetails, MediaError> {
        let (channel, info) = self
            .runtime
            .block_on(async {
                let query = self.client.query();
                let ch = query.channel_videos(channel_id.as_str()).await?;
                let about = query.channel_info(channel_id.as_str()).await.ok();
                Ok::<_, RpError>((ch, about))
            })
            .map_err(map_rustypipe_error)?;

        Ok(map_channel_details(channel, info, channel_id))
    }

    fn fetch_channel_feed(
        &self,
        channel_id: &ChannelId,
        kind: FeedKind,
    ) -> Result<Vec<FeedItem>, MediaError> {
        Ok(self
            .fetch_channel_tab_page(channel_id, None, kind, None)?
            .items)
    }

    fn search(
        &self,
        query_text: &str,
        filters: &SearchFilters,
        continuation: Option<&str>,
    ) -> Result<SearchResults, MediaError> {
        let (raw_items, next_token) = if let Some(ctoken) = continuation {
            let paginator = self
                .runtime
                .block_on(async {
                    self.client
                        .query()
                        .continuation::<YouTubeItem, _>(ctoken, ContinuationEndpoint::Search, None)
                        .await
                })
                .map_err(map_rustypipe_error)?;
            (paginator.items, paginator.ctoken)
        } else if is_default_search_filters(filters) {
            let res = self
                .runtime
                .block_on(async {
                    self.client
                        .query()
                        .search::<YouTubeItem, _>(query_text)
                        .await
                })
                .map_err(map_rustypipe_error)?;
            (res.items.items, res.items.ctoken)
        } else {
            let rp_filter = build_rustypipe_search_filter(filters);
            let res = self
                .runtime
                .block_on(async {
                    self.client
                        .query()
                        .search_filter::<YouTubeItem, _>(query_text, &rp_filter)
                        .await
                })
                .map_err(map_rustypipe_error)?;
            (res.items.items, res.items.ctoken)
        };

        let mut mapped = Vec::with_capacity(raw_items.len());
        for item in raw_items {
            match item {
                YouTubeItem::Video(v) => {
                    if filters.kind == SearchTypeFilter::Shorts && !v.is_short {
                        continue;
                    }
                    if let Some(summary) = map_video_item(v, None) {
                        mapped.push(SearchResultItem::Video(summary));
                    }
                }
                YouTubeItem::Channel(c) => {
                    if let Some(summary) = map_channel_item(c) {
                        mapped.push(SearchResultItem::Channel(summary));
                    }
                }
                YouTubeItem::Playlist(p) => {
                    if let Some(summary) = map_playlist_item(p) {
                        mapped.push(SearchResultItem::Playlist(summary));
                    }
                }
            }
        }

        Ok(SearchResults {
            query: query_text.to_owned(),
            items: mapped,
            continuation: next_token,
        })
    }

    fn fetch_playlist(
        &self,
        playlist_id: &PlaylistId,
    ) -> Result<(PlaylistSummary, Vec<PlaylistEntry>), MediaError> {
        if let Ok(first_page) = self.fetch_playlist_page(playlist_id, None, 0)
            && !first_page.entries.is_empty()
        {
            let mut summary = first_page.summary;
            let mut entries = first_page.entries;
            let mut next_tok = first_page.continuation;
            let mut extra_pages = 0usize;
            while let Some(tok) = next_tok.take() {
                if extra_pages >= 4 {
                    break;
                }
                extra_pages += 1;
                match self.fetch_playlist_page(playlist_id, Some(&tok), entries.len()) {
                    Ok(page) if !page.entries.is_empty() => {
                        entries.extend(page.entries);
                        next_tok = page.continuation;
                    }
                    _ => break,
                }
            }
            if summary.item_count < entries.len() {
                summary.item_count = entries.len();
            }
            return Ok((summary, entries));
        }

        let mut playlist = self
            .runtime
            .block_on(async {
                let query = self.client.query();
                let mut pl = query.playlist(playlist_id.as_str()).await?;
                // Expand up to 2 additional pages (typically up to ~300 entries) without stalling.
                let _ = pl.videos.extend_pages(&query, 2).await;
                Ok::<_, RpError>(pl)
            })
            .map_err(map_rustypipe_error)?;

        let entries: Vec<PlaylistEntry> = playlist
            .videos
            .items
            .drain(..)
            .enumerate()
            .filter_map(|(idx, item)| {
                let video = map_video_item(item, None)?;
                Some(PlaylistEntry {
                    entry_id: format!("{}:{idx}", video.id.as_str()),
                    video,
                    position: idx,
                    added_at_unix: 0,
                })
            })
            .collect();

        let thumbnail_url = best_thumbnail_url(&playlist.thumbnail)
            .or_else(|| entries.first().and_then(|e| e.video.thumbnail_url.clone()));
        let summary = PlaylistSummary {
            id: PlaylistId::try_new(&playlist.id).unwrap_or_else(|_| playlist_id.clone()),
            title: playlist.name,
            description: playlist
                .description
                .map(|d| d.to_plaintext())
                .unwrap_or_default(),
            item_count: usize::try_from(playlist.video_count).unwrap_or(entries.len()),
            thumbnail_url,
            is_local: false,
            is_protected: false,
            updated_at_unix: 0,
        };
        Ok((summary, entries))
    }

    fn fetch_comments(
        &self,
        video_id: &VideoId,
        continuation: Option<&str>,
    ) -> Result<(Vec<Comment>, Option<String>), MediaError> {
        self.runtime.block_on(async {
            let query = self.client.query();
            let raw_res =
                fetch_comments_innertube_raw(&query, video_id.as_str(), continuation).await;
            if let Ok((ref comments, _)) = raw_res
                && !comments.is_empty()
            {
                return raw_res;
            }

            let typed_res = if let Some(ctoken) = continuation {
                query.video_comments(ctoken, None).await
            } else {
                match query.video_details(video_id.as_str()).await {
                    Ok(details) => {
                        let token = details
                            .top_comments
                            .ctoken
                            .as_deref()
                            .or(details.latest_comments.ctoken.as_deref());
                        if let Some(ctoken) = token {
                            let cquery = match details.visitor_data.as_deref() {
                                Some(vd) => query.clone().visitor_data(vd),
                                None => query.clone(),
                            };
                            cquery
                                .video_comments(ctoken, details.visitor_data.as_deref())
                                .await
                        } else {
                            Ok(details.top_comments)
                        }
                    }
                    Err(err) => Err(err),
                }
            };

            match typed_res {
                Ok(paginator) if !paginator.items.is_empty() => {
                    let comments = paginator.items.into_iter().map(map_comment).collect();
                    Ok((comments, paginator.ctoken))
                }
                Ok(paginator) => match raw_res {
                    Ok(ok) => Ok(ok),
                    Err(_) => {
                        let comments = paginator.items.into_iter().map(map_comment).collect();
                        Ok((comments, paginator.ctoken))
                    }
                },
                Err(rp_err) => raw_res.map_err(|_| map_rustypipe_error(rp_err)),
            }
        })
    }
}

/// Converts [`SearchFilters`] into a `rustypipe` [`SearchFilter`] builder.
#[must_use]
pub fn build_rustypipe_search_filter(filters: &SearchFilters) -> SearchFilter {
    let mut out = SearchFilter::new();

    match filters.kind {
        SearchTypeFilter::All => {}
        SearchTypeFilter::Video | SearchTypeFilter::Shorts => {
            out = out.item_type(ItemType::Video);
        }
        SearchTypeFilter::Channel => {
            out = out.item_type(ItemType::Channel);
        }
        SearchTypeFilter::Playlist => {
            out = out.item_type(ItemType::Playlist);
        }
    }

    match filters.duration {
        SearchDurationFilter::Any => {}
        SearchDurationFilter::Short => {
            out = out.length(Length::Short);
        }
        SearchDurationFilter::Medium => {
            out = out.length(Length::Medium);
        }
        SearchDurationFilter::Long => {
            out = out.length(Length::Long);
        }
    }

    match filters.date {
        SearchDateFilter::Any => {}
        SearchDateFilter::LastHour => {
            out = out.date(UploadDate::Hour);
        }
        SearchDateFilter::Today => {
            out = out.date(UploadDate::Day);
        }
        SearchDateFilter::ThisWeek => {
            out = out.date(UploadDate::Week);
        }
        SearchDateFilter::ThisMonth => {
            out = out.date(UploadDate::Month);
        }
        SearchDateFilter::ThisYear => {
            out = out.date(UploadDate::Year);
        }
    }

    match filters.sort {
        SearchSortOrder::Relevance => {}
        SearchSortOrder::UploadDate => {
            out = out.sort(Order::Date);
        }
        SearchSortOrder::ViewCount => {
            out = out.sort(Order::Views);
        }
        SearchSortOrder::Rating => {
            out = out.sort(Order::Rating);
        }
    }

    for feat in &filters.features {
        let mapped = match feat {
            SearchFeatureFilter::Live => Feature::IsLive,
            SearchFeatureFilter::FourK => Feature::Is4k,
            SearchFeatureFilter::Hd => Feature::IsHd,
            SearchFeatureFilter::Subtitles => Feature::Subtitles,
            SearchFeatureFilter::CreativeCommons => Feature::CCommons,
            SearchFeatureFilter::Hdr => Feature::IsHdr,
        };
        out = out.feature(mapped);
    }

    out
}

/// Returns the default HTTP `User-Agent` matching a `rustypipe` mobile/TV [`ClientType`].
#[must_use]
pub fn default_stream_user_agent(client_type: ClientType) -> Option<String> {
    match client_type {
        ClientType::Ios => Some(
            "com.google.ios.youtube/20.03.02 (iPhone16,2; U; CPU iOS 18_2_1 like Mac OS X)"
                .to_owned(),
        ),
        ClientType::Android => {
            Some("com.google.android.youtube/19.44.38 (Linux; U; Android 11) gzip".to_owned())
        }
        ClientType::Tv => Some(
            "Mozilla/5.0 (SMART-TV; Linux; Tizen 5.0) AppleWebKit/538.1 (KHTML, like Gecko) Version/5.0 NativeTVAds Safari/538.1"
                .to_owned(),
        ),
        _ => None,
    }
}

/// Maps a `rustypipe` [`rp::VideoPlayer`] response into a canonical [`StreamManifest`].
#[must_use]
pub fn map_video_player(player: rp::VideoPlayer, fallback_id: &VideoId) -> StreamManifest {
    let stream_ua = default_stream_user_agent(player.client_type);
    map_video_player_with_user_agent(player, fallback_id, stream_ua)
}

/// Maps a `rustypipe` [`rp::VideoPlayer`] response into a canonical [`StreamManifest`] with an
/// explicit `stream_user_agent` header matching the upstream InnerTube client.
#[must_use]
pub fn map_video_player_with_user_agent(
    player: rp::VideoPlayer,
    fallback_id: &VideoId,
    stream_user_agent: Option<String>,
) -> StreamManifest {
    let video_id = VideoId::try_new(&player.details.id).unwrap_or_else(|_| fallback_id.clone());
    let mut video_streams =
        Vec::with_capacity(player.video_only_streams.len() + player.video_streams.len());

    for stream in player.video_only_streams {
        video_streams.push(VideoStream {
            url: stream.url,
            mime_type: normalize_video_mime_with_codec(&stream.mime, stream.format, stream.codec),
            height: stream.height,
            fps: infer_fps_from_label(u32::from(stream.fps), &stream.quality),
            bitrate_bps: u64::from(stream.average_bitrate.max(stream.bitrate)),
            is_hdr: stream.hdr,
            has_audio: false,
        });
    }
    for stream in player.video_streams {
        video_streams.push(VideoStream {
            url: stream.url,
            mime_type: normalize_video_mime_with_codec(&stream.mime, stream.format, stream.codec),
            height: stream.height,
            fps: infer_fps_from_label(u32::from(stream.fps), &stream.quality),
            bitrate_bps: u64::from(stream.average_bitrate.max(stream.bitrate)),
            is_hdr: stream.hdr,
            has_audio: true,
        });
    }
    video_streams.sort_by(|a, b| {
        b.height
            .cmp(&a.height)
            .then_with(|| b.fps.cmp(&a.fps))
            .then_with(|| b.bitrate_bps.cmp(&a.bitrate_bps))
    });

    let prefer_m4a = player.client_type == ClientType::Ios;
    let mut prioritized_audio: Vec<(u8, bool, u8, AudioStream)> = player
        .audio_streams
        .into_iter()
        .map(|a| {
            let priority = audio_track_priority(a.track.as_ref());
            let is_default = a.track.as_ref().is_some_and(|t| t.is_default);
            let format_rank: u8 = if prefer_m4a {
                match a.format {
                    rp::AudioFormat::M4a => 0,
                    _ => 1,
                }
            } else {
                0
            };
            let (language, track_name) = match a.track {
                Some(track) => {
                    let label = format_audio_track_label(&track);
                    (track.lang, Some(label))
                }
                None => (None, None),
            };
            (
                priority,
                is_default,
                format_rank,
                AudioStream {
                    url: a.url,
                    mime_type: normalize_audio_mime_with_codec(&a.mime, a.format, a.codec),
                    bitrate_bps: u64::from(a.average_bitrate.max(a.bitrate)),
                    language,
                    track_name,
                },
            )
        })
        .collect();
    prioritized_audio.sort_by_key(|(priority, is_default, format_rank, stream)| {
        (
            *priority,
            std::cmp::Reverse(*is_default),
            *format_rank,
            std::cmp::Reverse(stream.bitrate_bps),
        )
    });
    let audio_streams: Vec<AudioStream> = prioritized_audio
        .into_iter()
        .map(|(_, _, _, s)| s)
        .collect();

    let captions = player
        .subtitles
        .into_iter()
        .map(|sub| CaptionTrack {
            language_code: sub.lang,
            label: sub.lang_name,
            url: sub.url,
            is_auto_generated: sub.auto_generated,
        })
        .collect();

    let storyboard = player
        .preview_frames
        .into_iter()
        .max_by_key(|f| f.frame_width.saturating_mul(f.frame_height))
        .map(|f| StoryboardSpec {
            template_url: f.url_template,
            frame_width: f.frame_width,
            frame_height: f.frame_height,
            cols: f.frames_per_page_x,
            rows: f.frames_per_page_y,
            interval_ms: f.duration_per_frame,
        });

    StreamManifest {
        video_id,
        video_streams,
        audio_streams,
        hls_manifest_url: player.hls_manifest_url,
        captions,
        storyboard,
        expires_at_unix: Some(player.valid_until.unix_timestamp()),
        stream_user_agent,
    }
}

/// Maps a `rustypipe` [`rp::VideoDetails`] payload into a canonical [`VideoDetails`].
///
/// # Errors
/// Returns [`MediaError::Parse`] if the uploader channel ID is malformed.
pub fn map_video_details(
    details: rp::VideoDetails,
    fallback_id: &VideoId,
) -> Result<VideoDetails, MediaError> {
    let id = VideoId::try_new(&details.id).unwrap_or_else(|_| fallback_id.clone());
    let channel_id = ChannelId::try_new(&details.channel.id)
        .map_err(|err| MediaError::Parse(format!("invalid channel id: {err}")))?;

    let summary = VideoSummary {
        id: id.clone(),
        title: details.name,
        channel_id,
        channel_name: details.channel.name,
        duration_secs: None,
        view_count: Some(details.view_count),
        published_unix: details.publish_date.map(|dt| dt.unix_timestamp()),
        thumbnail_url: Some(format!(
            "https://i.ytimg.com/vi/{}/hqdefault.jpg",
            id.as_str()
        )),
        kind: if details.is_live {
            FeedKind::Live
        } else {
            FeedKind::Videos
        },
        is_live: details.is_live,
        is_upcoming: false,
    };

    let chapters = details
        .chapters
        .into_iter()
        .map(|ch| Chapter {
            title: ch.name,
            start_secs: u64::from(ch.position),
            thumbnail_url: best_thumbnail_url(&ch.thumbnail),
        })
        .collect();

    let related = details
        .recommended
        .items
        .into_iter()
        .filter_map(|item| map_video_item(item, None))
        .collect();

    Ok(VideoDetails {
        summary,
        description: details.description.to_plaintext(),
        like_count: details.like_count.map(u64::from),
        channel_verified: details.channel.verification.verified(),
        channel_avatar_url: best_thumbnail_url(&details.channel.avatar),
        chapters,
        playability: VideoPlayability::Playable,
        related,
    })
}

fn extract_channel_title_from_browse(raw: &str) -> Option<String> {
    let root: serde_json::Value = serde_json::from_str(raw).ok()?;
    for ptr in [
        "/metadata/channelMetadataRenderer/title",
        "/header/pageHeaderRenderer/pageTitle",
        "/header/c4TabbedHeaderRenderer/title",
        "/microformat/microformatDataRenderer/title",
    ] {
        if let Some(title) = root
            .pointer(ptr)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(title.to_owned());
        }
    }
    None
}

fn map_channel_details<T>(
    channel: rp::Channel<T>,
    info: Option<rp::ChannelInfo>,
    fallback_id: &ChannelId,
) -> ChannelDetails {
    let id = ChannelId::try_new(&channel.id).unwrap_or_else(|_| fallback_id.clone());
    let (description, subscriber_count, country) = match info {
        Some(about) => (
            if about.description.is_empty() {
                channel.description
            } else {
                about.description
            },
            about.subscriber_count.or(channel.subscriber_count),
            about.country.map(|c| c.to_string()),
        ),
        None => (channel.description, channel.subscriber_count, None),
    };

    ChannelDetails {
        summary: ChannelSummary {
            id,
            name: channel.name,
            handle: channel.handle,
            avatar_url: best_thumbnail_url(&channel.avatar),
            subscriber_count,
            is_verified: channel.verification.verified(),
        },
        description,
        banner_url: best_thumbnail_url(&channel.banner),
        country,
    }
}

fn map_video_item(
    item: rp::VideoItem,
    fallback_channel: Option<&(ChannelId, String)>,
) -> Option<VideoSummary> {
    let id = VideoId::try_new(&item.id).ok()?;
    let (channel_id, channel_name) = match item.channel {
        Some(ch) => {
            let cid = ChannelId::try_new(&ch.id)
                .ok()
                .or_else(|| fallback_channel.map(|(f, _)| f.clone()))
                .or_else(|| ChannelId::try_new("UCunknown").ok())?;
            let cname = if ch.name.trim().is_empty() {
                fallback_channel
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| "Unknown Channel".to_owned())
            } else {
                ch.name
            };
            (cid, cname)
        }
        None => match fallback_channel {
            Some(fb) => fb.clone(),
            None => (
                ChannelId::try_new("UCunknown").ok()?,
                "Unknown Channel".to_owned(),
            ),
        },
    };

    let kind = if item.is_live {
        FeedKind::Live
    } else if item.is_short {
        FeedKind::Shorts
    } else {
        FeedKind::Videos
    };

    let thumbnail_url = best_thumbnail_url(&item.thumbnail).or_else(|| {
        Some(format!(
            "https://i.ytimg.com/vi/{}/hqdefault.jpg",
            id.as_str()
        ))
    });

    Some(VideoSummary {
        id,
        title: item.name,
        channel_id,
        channel_name,
        duration_secs: item.duration.map(u64::from),
        view_count: item.view_count,
        published_unix: item.publish_date.map(|dt| dt.unix_timestamp()),
        thumbnail_url,
        kind,
        is_live: item.is_live,
        is_upcoming: item.is_upcoming,
    })
}

fn map_channel_item(item: rp::ChannelItem) -> Option<ChannelSummary> {
    let id = ChannelId::try_new(&item.id).ok()?;
    Some(ChannelSummary {
        id,
        name: item.name,
        handle: item.handle,
        avatar_url: best_thumbnail_url(&item.avatar),
        subscriber_count: item.subscriber_count,
        is_verified: item.verification.verified(),
    })
}

fn map_playlist_item(item: rp::PlaylistItem) -> Option<PlaylistSummary> {
    let id = PlaylistId::try_new(&item.id).ok()?;
    Some(PlaylistSummary {
        id,
        title: item.name,
        description: String::new(),
        item_count: item
            .video_count
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0),
        thumbnail_url: best_thumbnail_url(&item.thumbnail),
        is_local: false,
        is_protected: false,
        updated_at_unix: 0,
    })
}

fn map_comment(comment: rp::Comment) -> Comment {
    let (author, author_channel_id, author_avatar_url) = match comment.author {
        Some(tag) => (
            tag.name,
            ChannelId::try_new(&tag.id).ok(),
            best_thumbnail_url(&tag.avatar),
        ),
        None => ("Unknown".to_owned(), None, None),
    };
    Comment {
        id: comment.id,
        author,
        author_channel_id,
        author_avatar_url,
        text: comment.text.to_plaintext(),
        published_label: comment.publish_date_txt,
        like_count: u64::from(comment.like_count.unwrap_or(0)),
        is_pinned: comment.pinned,
        is_hearted: comment.hearted,
        reply_count: u64::from(comment.reply_count),
    }
}

/// Returns `true` when `filters` uses default settings across all search dimensions so
/// native unfiltered search parameters can be used directly.
#[must_use]
pub fn is_default_search_filters(filters: &SearchFilters) -> bool {
    filters.kind == SearchTypeFilter::All
        && filters.duration == SearchDurationFilter::Any
        && filters.date == SearchDateFilter::Any
        && filters.sort == SearchSortOrder::Relevance
        && filters.features.is_empty()
}

/// Promotes `preferred` to index `0` of `base` while preserving the relative order of all other
/// InnerTube client fallbacks without duplicates.
#[must_use]
pub fn prioritize_client_order(
    base: [ClientType; 5],
    preferred: Option<ClientType>,
) -> [ClientType; 5] {
    let Some(winner) = preferred else {
        return base;
    };
    let mut out = base;
    if let Some(pos) = out.iter().position(|&c| c == winner)
        && pos > 0
    {
        out[..=pos].rotate_right(1);
    }
    out
}

fn encode_client_type(client: ClientType) -> u8 {
    match client {
        ClientType::Ios => 1,
        ClientType::Android => 2,
        ClientType::Tv => 3,
        ClientType::Desktop => 4,
        ClientType::Mobile => 5,
        _ => 0,
    }
}

fn decode_client_type(code: u8) -> Option<ClientType> {
    match code {
        1 => Some(ClientType::Ios),
        2 => Some(ClientType::Android),
        3 => Some(ClientType::Tv),
        4 => Some(ClientType::Desktop),
        5 => Some(ClientType::Mobile),
        _ => None,
    }
}

fn record_preferred_client(slot: &AtomicU8, client: ClientType) {
    let encoded = encode_client_type(client);
    if encoded != 0 {
        slot.store(encoded, Ordering::Relaxed);
    }
}

fn player_has_streams(player: &rp::VideoPlayer) -> bool {
    !player.video_streams.is_empty()
        || !player.video_only_streams.is_empty()
        || !player.audio_streams.is_empty()
        || player.hls_manifest_url.is_some()
}

/// Returns `true` when `manifest` contains at least one playable video, audio, or HLS stream URL.
#[must_use]
pub fn has_playable_streams(manifest: &StreamManifest) -> bool {
    !manifest.video_streams.is_empty()
        || !manifest.audio_streams.is_empty()
        || manifest.hls_manifest_url.is_some()
}

/// Returns a lower-is-better priority rank for a `rustypipe` audio track so single-track,
/// creator-original, and default tracks always sort ahead of dubbed, AI auto-dubbed, and
/// descriptive tracks regardless of bitrate differences.
#[must_use]
pub fn audio_track_priority(track: Option<&rp::AudioTrack>) -> u8 {
    match track {
        None => 0,
        Some(t) => match t.track_type {
            Some(rp::AudioTrackType::Original) => 0,
            None if t.is_default => 1,
            None => 2,
            Some(rp::AudioTrackType::Dubbed) => 3,
            Some(rp::AudioTrackType::DubbedAuto) => 4,
            Some(rp::AudioTrackType::Descriptive) => 5,
            Some(_) => 4,
        },
    }
}

fn format_audio_track_label(track: &rp::AudioTrack) -> String {
    let base = track.lang_name.trim();
    let lower = base.to_ascii_lowercase();
    match track.track_type {
        Some(rp::AudioTrackType::Original) if !lower.contains("original") => {
            if base.is_empty() {
                "Original".to_owned()
            } else {
                format!("{base} (Original)")
            }
        }
        Some(rp::AudioTrackType::DubbedAuto)
            if !lower.contains("auto") && !lower.contains("dub") =>
        {
            if base.is_empty() {
                "Auto-dubbed".to_owned()
            } else {
                format!("{base} (Auto-dubbed)")
            }
        }
        Some(rp::AudioTrackType::Descriptive) if !lower.contains("descriptive") => {
            if base.is_empty() {
                "Descriptive".to_owned()
            } else {
                format!("{base} (Descriptive)")
            }
        }
        _ => base.to_owned(),
    }
}

/// Ensures a video stream MIME string carries a canonical `codecs="..."` token (`av01`, `vp9`,
/// `avc1`, `mp4v`) when codec metadata is known from `rustypipe`, while preserving valid RFC 6381
/// codec strings already present in `raw_mime`.
#[must_use]
pub fn normalize_video_mime_with_codec(
    raw_mime: &str,
    format: rp::VideoFormat,
    codec: rp::VideoCodec,
) -> String {
    let trimmed = raw_mime.trim();
    if has_non_empty_codecs_param(trimmed) {
        return trimmed.to_owned();
    }
    let container = if !trimmed.is_empty() {
        trimmed.split(';').next().unwrap_or(trimmed).trim()
    } else {
        match format {
            rp::VideoFormat::Webm => "video/webm",
            rp::VideoFormat::Mp4 => "video/mp4",
            rp::VideoFormat::ThreeGp => "video/3gpp",
            _ => "video/mp4",
        }
    };
    let codec_token = match codec {
        rp::VideoCodec::Av01 => Some("av01"),
        rp::VideoCodec::Vp9 => Some("vp9"),
        rp::VideoCodec::Avc1 => Some("avc1"),
        rp::VideoCodec::Mp4v => Some("mp4v"),
        _ => None,
    };
    match codec_token {
        Some(token) => format!("{container}; codecs=\"{token}\""),
        None => container.to_owned(),
    }
}

/// Resolves integer stream frame rate from an explicit FPS value or a quality label such as
/// `"1080p60"` or `"720p50 HDR"`, defaulting to `30` when neither provides a positive rate.
#[must_use]
pub fn infer_fps_from_label(explicit_fps: u32, label: &str) -> u32 {
    if explicit_fps > 0 {
        return explicit_fps;
    }
    for token in label.split(|c: char| !c.is_ascii_alphanumeric()) {
        let lower = token.to_ascii_lowercase();
        if let Some((height_part, fps_part)) = lower.split_once('p')
            && !height_part.is_empty()
            && height_part.bytes().all(|b| b.is_ascii_digit())
            && !fps_part.is_empty()
            && fps_part.bytes().all(|b| b.is_ascii_digit())
            && let Ok(parsed) = fps_part.parse::<u32>()
            && parsed > 0
        {
            return parsed;
        }
    }
    30
}

fn normalize_audio_mime_with_codec(
    raw_mime: &str,
    format: rp::AudioFormat,
    codec: rp::AudioCodec,
) -> String {
    let trimmed = raw_mime.trim();
    if has_non_empty_codecs_param(trimmed) {
        return trimmed.to_owned();
    }
    let container = if !trimmed.is_empty() {
        trimmed.split(';').next().unwrap_or(trimmed).trim()
    } else {
        match format {
            rp::AudioFormat::Webm => "audio/webm",
            rp::AudioFormat::M4a => "audio/mp4",
            _ => "audio/mp4",
        }
    };
    let codec_token = match codec {
        rp::AudioCodec::Opus => Some("opus"),
        rp::AudioCodec::Mp4a => Some("mp4a.40.2"),
        rp::AudioCodec::Ac3 => Some("ac-3"),
        rp::AudioCodec::Ec3 => Some("ec-3"),
        _ => None,
    };
    match codec_token {
        Some(token) => format!("{container}; codecs=\"{token}\""),
        None => container.to_owned(),
    }
}

fn has_non_empty_codecs_param(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    let Some(idx) = lower.find("codecs=") else {
        return false;
    };
    let after = lower[idx + "codecs=".len()..].trim();
    let val = after
        .strip_prefix('"')
        .and_then(|s| s.split('"').next())
        .unwrap_or_else(|| after.split(';').next().unwrap_or(""));
    !val.trim().is_empty()
}

/// Normalizes protocol-relative thumbnail URLs (`//...`) into explicit `https://` URLs.
#[must_use]
pub fn normalize_thumbnail_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

fn best_thumbnail_url(thumbs: &[rp::Thumbnail]) -> Option<String> {
    thumbs
        .iter()
        .filter(|t| !t.url.trim().is_empty())
        .max_by_key(|t| t.width.saturating_mul(t.height))
        .or_else(|| thumbs.iter().rev().find(|t| !t.url.trim().is_empty()))
        .map(|t| normalize_thumbnail_url(&t.url))
}

async fn fetch_player_multi_client(
    query: &rustypipe::client::RustyPipeQuery,
    video_id: &str,
    clients: &[ClientType],
) -> Result<rp::VideoPlayer, RpError> {
    let mut last_err: Option<RpError> = None;
    let mut empty_fallback: Option<rp::VideoPlayer> = None;

    for &client in clients {
        match query.player_from_client(video_id, client).await {
            Ok(player) => {
                let has_streams = !player.video_streams.is_empty()
                    || !player.video_only_streams.is_empty()
                    || !player.audio_streams.is_empty()
                    || player.hls_manifest_url.is_some();
                if has_streams {
                    return Ok(player);
                }
                if empty_fallback.is_none() {
                    empty_fallback = Some(player);
                }
            }
            Err(err) => {
                if is_terminal_player_error(&err) {
                    return Err(err);
                }
                log::debug!("rustypipe {client:?} player attempt failed for {video_id}: {err}");
                last_err = Some(err);
            }
        }
    }

    if let Some(player) = empty_fallback {
        return Ok(player);
    }

    Err(last_err.unwrap_or_else(|| RpError::Other("no rustypipe player clients available".into())))
}

fn is_terminal_player_error(err: &RpError) -> bool {
    matches!(
        err,
        RpError::Extraction(
            ExtractionError::NotFound { .. }
                | ExtractionError::Unavailable {
                    reason: UnavailabilityReason::Private
                        | UnavailabilityReason::Deleted
                        | UnavailabilityReason::MembersOnly
                        | UnavailabilityReason::Paid,
                    ..
                }
        )
    )
}

fn merge_player_into_details(details: &mut VideoDetails, player: &rp::VideoPlayer) {
    if details.summary.duration_secs.is_none() && player.details.duration > 0 {
        details.summary.duration_secs = Some(u64::from(player.details.duration));
    }
    if let Some(thumb) = best_thumbnail_url(&player.details.thumbnail) {
        details.summary.thumbnail_url = Some(thumb);
    }
    if player.details.is_live {
        details.summary.is_live = true;
        details.summary.kind = FeedKind::Live;
    }
    if player.drm.is_some()
        && player.video_streams.is_empty()
        && player.video_only_streams.is_empty()
        && player.audio_streams.is_empty()
    {
        details.playability = VideoPlayability::DrmProtected;
    }
}

fn details_from_player(
    player: &rp::VideoPlayer,
    fallback_id: &VideoId,
) -> Result<VideoDetails, MediaError> {
    let id = VideoId::try_new(&player.details.id).unwrap_or_else(|_| fallback_id.clone());
    let channel_id = ChannelId::try_new(&player.details.channel_id)
        .or_else(|_| ChannelId::try_new("UCunknown"))
        .map_err(|err| MediaError::Parse(format!("invalid player channel id: {err}")))?;
    let thumbnail_url = best_thumbnail_url(&player.details.thumbnail).or_else(|| {
        Some(format!(
            "https://i.ytimg.com/vi/{}/hqdefault.jpg",
            id.as_str()
        ))
    });
    let playability = if player.drm.is_some()
        && player.video_streams.is_empty()
        && player.video_only_streams.is_empty()
    {
        VideoPlayability::DrmProtected
    } else {
        VideoPlayability::Playable
    };

    Ok(VideoDetails {
        summary: VideoSummary {
            id,
            title: player
                .details
                .name
                .clone()
                .unwrap_or_else(|| fallback_id.as_str().to_owned()),
            channel_id,
            channel_name: player
                .details
                .channel_name
                .clone()
                .unwrap_or_else(|| "Unknown Channel".to_owned()),
            duration_secs: (player.details.duration > 0)
                .then_some(u64::from(player.details.duration)),
            view_count: player.details.view_count,
            published_unix: None,
            thumbnail_url,
            kind: if player.details.is_live {
                FeedKind::Live
            } else {
                FeedKind::Videos
            },
            is_live: player.details.is_live,
            is_upcoming: false,
        },
        description: player.details.description.clone().unwrap_or_default(),
        like_count: None,
        channel_verified: false,
        channel_avatar_url: None,
        chapters: Vec::new(),
        playability,
        related: Vec::new(),
    })
}

fn map_unavailability_to_playability(reason: UnavailabilityReason, msg: &str) -> VideoPlayability {
    match reason {
        UnavailabilityReason::Private => VideoPlayability::Private,
        UnavailabilityReason::MembersOnly | UnavailabilityReason::Paid => {
            VideoPlayability::MembersOnly
        }
        _ => VideoPlayability::Unavailable {
            reason: format!("{reason}: {msg}"),
        },
    }
}

async fn fetch_comments_innertube_raw(
    query: &rustypipe::client::RustyPipeQuery,
    video_id: &str,
    continuation: Option<&str>,
) -> Result<(Vec<Comment>, Option<String>), MediaError> {
    let (ctoken, visitor_data) = if let Some(tok) = continuation {
        (tok.to_owned(), None)
    } else {
        let next_body = serde_json::json!({
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        let raw_next = query
            .raw(ClientType::Desktop, "next", &next_body)
            .await
            .map_err(map_rustypipe_error)?;
        let Some((token, vd)) = extract_comment_continuation_token(&raw_next)? else {
            return Ok((Vec::new(), None));
        };
        (token, vd)
    };

    let cquery = match visitor_data {
        Some(vd) => query.clone().visitor_data(vd),
        None => query.clone(),
    };
    let cont_body = serde_json::json!({
        "continuation": ctoken,
    });
    let raw_comments = cquery
        .raw(ClientType::Desktop, "next", &cont_body)
        .await
        .map_err(map_rustypipe_error)?;
    parse_innertube_comments_json(&raw_comments)
}

/// Extracts the initial comments continuation token and optional `visitorData` from a YouTube
/// InnerTube `/youtubei/v1/next` response JSON payload.
///
/// Checks both primary `comment-item-section` renderers and `engagement-panel-comments-section`
/// sort menus/contents so comments stay resilient across upstream layout experiments.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn extract_comment_continuation_token(
    json: &str,
) -> Result<Option<(String, Option<String>)>, MediaError> {
    let root: serde_json::Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube next json: {err}")))?;
    let visitor_data = root
        .pointer("/responseContext/visitorData")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if let Some(items) = root
        .pointer("/contents/twoColumnWatchNextResults/results/results/contents")
        .and_then(serde_json::Value::as_array)
    {
        for item in items {
            let Some(isr) = item.get("itemSectionRenderer") else {
                continue;
            };
            let is_comments_section = isr
                .get("sectionIdentifier")
                .and_then(serde_json::Value::as_str)
                == Some("comment-item-section")
                || isr.get("targetId").and_then(serde_json::Value::as_str)
                    == Some("comments-section");
            if !is_comments_section {
                continue;
            }
            if let Some(contents) = isr.get("contents").and_then(serde_json::Value::as_array) {
                for entry in contents {
                    if let Some(tok) = entry
                        .pointer("/continuationItemRenderer/continuationEndpoint")
                        .and_then(extract_token_from_endpoint)
                    {
                        return Ok(Some((tok, visitor_data)));
                    }
                }
            }
        }
    }

    if let Some(panels) = root
        .get("engagementPanels")
        .and_then(serde_json::Value::as_array)
    {
        for panel in panels {
            let Some(renderer) = panel.get("engagementPanelSectionListRenderer") else {
                continue;
            };
            if renderer.get("targetId").and_then(serde_json::Value::as_str)
                != Some("engagement-panel-comments-section")
            {
                continue;
            }
            if let Some(sub_items) = renderer
                .pointer("/header/engagementPanelTitleHeaderRenderer/menu/sortFilterSubMenuRenderer/subMenuItems")
                .and_then(serde_json::Value::as_array)
            {
                for sub in sub_items {
                    if let Some(tok) = sub
                        .get("serviceEndpoint")
                        .and_then(extract_token_from_endpoint)
                    {
                        return Ok(Some((tok, visitor_data)));
                    }
                }
            }
            if let Some(sections) = renderer
                .pointer("/content/sectionListRenderer/contents")
                .and_then(serde_json::Value::as_array)
            {
                for sec in sections {
                    if let Some(entries) = sec
                        .pointer("/itemSectionRenderer/contents")
                        .and_then(serde_json::Value::as_array)
                    {
                        for entry in entries {
                            if let Some(tok) = entry
                                .pointer("/continuationItemRenderer/continuationEndpoint")
                                .and_then(extract_token_from_endpoint)
                            {
                                return Ok(Some((tok, visitor_data)));
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(None)
}

/// Parses a YouTube InnerTube `/youtubei/v1/next` comments continuation response into canonical
/// [`Comment`] items and an optional next-page continuation token.
///
/// Supports both `commentViewModel` + `frameworkUpdates.entityBatchUpdate.mutations` payloads and
/// legacy `commentRenderer` threads.
///
/// # Errors
/// Returns [`MediaError::Parse`] if `json` is malformed.
pub fn parse_innertube_comments_json(
    json: &str,
) -> Result<(Vec<Comment>, Option<String>), MediaError> {
    let root: serde_json::Value = serde_json::from_str(json)
        .map_err(|err| MediaError::Parse(format!("invalid innertube comments json: {err}")))?;

    let mut comment_entities: HashMap<&str, &serde_json::Value> = HashMap::new();
    let mut surface_entities: HashMap<&str, &serde_json::Value> = HashMap::new();
    let mut toolbar_states: HashMap<&str, &serde_json::Value> = HashMap::new();

    if let Some(mutations) = root
        .pointer("/frameworkUpdates/entityBatchUpdate/mutations")
        .and_then(serde_json::Value::as_array)
    {
        for m in mutations {
            let Some(key) = m.get("entityKey").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(payload) = m.get("payload") else {
                continue;
            };
            if let Some(ce) = payload.get("commentEntityPayload") {
                comment_entities.insert(key, ce);
            } else if let Some(se) = payload.get("commentSurfaceEntityPayload") {
                surface_entities.insert(key, se);
            } else if let Some(ts) = payload.get("engagementToolbarStateEntityPayload") {
                toolbar_states.insert(key, ts);
            }
        }
    }

    let mut comments = Vec::new();
    let mut next_continuation: Option<String> = None;

    if let Some(endpoints) = root
        .get("onResponseReceivedEndpoints")
        .and_then(serde_json::Value::as_array)
    {
        for ep in endpoints {
            let items = ep
                .pointer("/reloadContinuationItemsCommand/continuationItems")
                .or_else(|| ep.pointer("/appendContinuationItemsAction/continuationItems"))
                .and_then(serde_json::Value::as_array);
            let Some(items) = items else {
                continue;
            };
            for item in items {
                if let Some(thread) = item.get("commentThreadRenderer") {
                    let is_pinned = thread
                        .get("renderingPriority")
                        .and_then(serde_json::Value::as_str)
                        == Some("RENDERING_PRIORITY_PINNED_COMMENT");
                    let mapped = thread
                        .pointer("/commentViewModel/commentViewModel")
                        .and_then(|vm| {
                            map_comment_viewmodel_json(
                                vm,
                                is_pinned,
                                &comment_entities,
                                &surface_entities,
                                &toolbar_states,
                            )
                        })
                        .or_else(|| {
                            thread
                                .pointer("/comment/commentRenderer")
                                .and_then(|cr| map_legacy_comment_renderer_json(cr, is_pinned))
                        });
                    if let Some(c) = mapped {
                        comments.push(c);
                    }
                } else if let Some(vm) = item.get("commentViewModel")
                    && let Some(c) = map_comment_viewmodel_json(
                        vm,
                        false,
                        &comment_entities,
                        &surface_entities,
                        &toolbar_states,
                    )
                {
                    comments.push(c);
                } else if let Some(cr) = item.get("commentRenderer")
                    && let Some(c) = map_legacy_comment_renderer_json(cr, false)
                {
                    comments.push(c);
                } else if next_continuation.is_none()
                    && let Some(cont) = item.get("continuationItemRenderer")
                {
                    next_continuation = cont
                        .get("continuationEndpoint")
                        .and_then(extract_token_from_endpoint)
                        .or_else(|| {
                            cont.pointer("/button/buttonRenderer/command")
                                .and_then(extract_token_from_endpoint)
                        });
                }
            }
        }
    }

    Ok((comments, next_continuation))
}

fn map_comment_viewmodel_json(
    vm: &serde_json::Value,
    is_pinned: bool,
    comment_entities: &HashMap<&str, &serde_json::Value>,
    surface_entities: &HashMap<&str, &serde_json::Value>,
    toolbar_states: &HashMap<&str, &serde_json::Value>,
) -> Option<Comment> {
    let comment_key = vm.get("commentKey").and_then(serde_json::Value::as_str)?;
    let ce = comment_entities.get(comment_key)?;
    let comment_id = vm
        .get("commentId")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            ce.pointer("/properties/commentId")
                .and_then(serde_json::Value::as_str)
        })
        .unwrap_or_default()
        .to_owned();

    let surface_key = vm
        .get("commentSurfaceKey")
        .and_then(serde_json::Value::as_str);
    let surface = surface_key.and_then(|k| surface_entities.get(k).copied());

    let mut text = ce
        .pointer("/properties/content/content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if text.trim().is_empty()
        && let Some(transcript) = surface.and_then(|sf| {
            sf.pointer(
                "/voiceReplyContainerViewModel/voiceReplyContainerViewModel/transcriptText/content",
            )
            .and_then(serde_json::Value::as_str)
        })
    {
        text = transcript.to_owned();
    }
    if text.trim().is_empty() {
        return None;
    }

    let author = ce
        .pointer("/author/displayName")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown")
        .to_owned();
    let author_channel_id = ce
        .pointer("/author/channelId")
        .and_then(serde_json::Value::as_str)
        .and_then(|id| ChannelId::try_new(id).ok());
    let author_avatar_url = ce
        .pointer("/author/avatarThumbnailUrl")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            surface.and_then(|sf| {
                sf.pointer("/avatar/avatarViewModel/image/sources")
                    .and_then(serde_json::Value::as_array)
                    .and_then(|arr| arr.last())
                    .and_then(|s| s.get("url"))
                    .and_then(serde_json::Value::as_str)
            })
        })
        .or_else(|| {
            ce.pointer("/avatar/image/sources")
                .and_then(serde_json::Value::as_array)
                .and_then(|arr| arr.last())
                .and_then(|s| s.get("url"))
                .and_then(serde_json::Value::as_str)
        })
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());

    let published_label = ce
        .pointer("/properties/publishedTime")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let like_count = ce
        .pointer("/toolbar/likeCountNotliked")
        .and_then(serde_json::Value::as_str)
        .map_or(0, parse_compact_count);
    let reply_count = ce
        .pointer("/toolbar/replyCount")
        .and_then(serde_json::Value::as_str)
        .map_or(0, parse_compact_count);

    let toolbar_state_key = vm
        .get("toolbarStateKey")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            ce.pointer("/properties/toolbarStateKey")
                .and_then(serde_json::Value::as_str)
        });
    let is_hearted = toolbar_state_key
        .and_then(|k| toolbar_states.get(k))
        .and_then(|ts| ts.get("heartState"))
        .and_then(serde_json::Value::as_str)
        == Some("TOOLBAR_HEART_STATE_HEARTED");

    Some(Comment {
        id: comment_id,
        author,
        author_channel_id,
        author_avatar_url,
        text,
        published_label,
        like_count,
        is_pinned,
        is_hearted,
        reply_count,
    })
}

fn map_legacy_comment_renderer_json(cr: &serde_json::Value, is_pinned: bool) -> Option<Comment> {
    let text = extract_yt_text(cr.get("contentText")?);
    if text.trim().is_empty() {
        return None;
    }
    let id = cr
        .get("commentId")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let author = cr
        .get("authorText")
        .map(extract_yt_text)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Unknown".to_owned());
    let author_channel_id = cr
        .pointer("/authorEndpoint/browseEndpoint/browseId")
        .and_then(serde_json::Value::as_str)
        .and_then(|cid| ChannelId::try_new(cid).ok());
    let author_avatar_url = cr
        .pointer("/authorThumbnail/thumbnails")
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(serde_json::Value::as_str)
        .map(normalize_thumbnail_url)
        .filter(|u| !u.is_empty());
    let published_label = cr
        .get("publishedTimeText")
        .map(extract_yt_text)
        .unwrap_or_default();
    let like_count = cr
        .get("voteCount")
        .map(extract_yt_text)
        .map_or(0, |s| parse_compact_count(&s));
    let reply_count = cr
        .get("replyCount")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let is_hearted = cr
        .pointer("/actionButtons/commentActionButtonsRenderer/creatorHeart/creatorHeartRenderer/isHearted")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    Some(Comment {
        id,
        author,
        author_channel_id,
        author_avatar_url,
        text,
        published_label,
        like_count,
        is_pinned,
        is_hearted,
        reply_count,
    })
}

fn extract_token_from_endpoint(endpoint: &serde_json::Value) -> Option<String> {
    if let Some(tok) = endpoint
        .pointer("/continuationCommand/token")
        .and_then(serde_json::Value::as_str)
        .filter(|t| !t.is_empty())
    {
        return Some(tok.to_owned());
    }
    if let Some(cmds) = endpoint
        .pointer("/commandExecutorCommand/commands")
        .and_then(serde_json::Value::as_array)
    {
        for cmd in cmds {
            if let Some(tok) = cmd
                .pointer("/continuationCommand/token")
                .and_then(serde_json::Value::as_str)
                .filter(|t| !t.is_empty())
            {
                return Some(tok.to_owned());
            }
        }
    }
    None
}

fn extract_yt_text(val: &serde_json::Value) -> String {
    if let Some(simple) = val.get("simpleText").and_then(serde_json::Value::as_str) {
        return simple.to_owned();
    }
    if let Some(runs) = val.get("runs").and_then(serde_json::Value::as_array) {
        let mut out = String::new();
        for run in runs {
            if let Some(part) = run.get("text").and_then(serde_json::Value::as_str) {
                out.push_str(part);
            }
        }
        return out;
    }
    String::new()
}

fn parse_compact_count(raw: &str) -> u64 {
    let cleaned = raw.trim().replace(',', "");
    if cleaned.is_empty() {
        return 0;
    }
    let upper = cleaned.to_ascii_uppercase();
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
        .map_or(0, |v| (v * mult).round() as u64)
}

fn parse_rustypipe_country(region: Option<&str>) -> Country {
    region
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .and_then(|code| {
            serde_json::from_value::<Country>(serde_json::Value::String(code.to_ascii_uppercase()))
                .ok()
        })
        .unwrap_or(Country::Us)
}

/// Maps a [`rustypipe::error::Error`] into a canonical [`MediaError`].
#[must_use]
pub fn map_rustypipe_error(err: RpError) -> MediaError {
    match err {
        RpError::Extraction(ExtractionError::NotFound { id, msg }) => {
            MediaError::NotFound(format!("{id}: {msg}"))
        }
        RpError::Extraction(ExtractionError::Unavailable { reason, msg }) => match reason {
            UnavailabilityReason::IpBan
            | UnavailabilityReason::VpnBan
            | UnavailabilityReason::Captcha
            | UnavailabilityReason::TryAgain => MediaError::RateLimited(format!("{reason}: {msg}")),
            UnavailabilityReason::Deleted => MediaError::NotFound(format!("deleted: {msg}")),
            _ => MediaError::Unavailable(format!("{reason}: {msg}")),
        },
        RpError::Extraction(
            ExtractionError::InvalidData(msg)
            | ExtractionError::Deobfuscation(msg)
            | ExtractionError::Botguard(msg),
        ) => MediaError::Parse(msg.into_owned()),
        RpError::Extraction(other) => MediaError::Parse(other.to_string()),
        RpError::HttpStatus(404, msg) => MediaError::NotFound(msg.into_owned()),
        RpError::HttpStatus(429, msg) => MediaError::RateLimited(msg.into_owned()),
        RpError::HttpStatus(code, msg) => MediaError::Network(format!("http {code}: {msg}")),
        RpError::Http(msg) => MediaError::Network(msg.into_owned()),
        RpError::Auth(auth) => MediaError::Unavailable(auth.to_string()),
        RpError::Other(msg) => MediaError::Network(msg.into_owned()),
    }
}
