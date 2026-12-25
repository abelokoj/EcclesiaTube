//! Conditional HTTP ETag / `If-Modified-Since` Atom/RSS channel feed fetcher and parallel
//! batched subscription refresher.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ecclesia_tube_core::{ChannelId, FeedItem, FeedKind, MediaError, VideoId, VideoSummary};
use quick_xml::events::{BytesRef, Event};
use quick_xml::{Reader, XmlVersion};
use serde::{Deserialize, Serialize};

use crate::ExtractError;

/// Default YouTube Atom/RSS feed base URL.
pub const DEFAULT_RSS_BASE_URL: &str = "https://www.youtube.com/feeds/videos.xml";

/// Conditional HTTP fetch result for an Atom/RSS channel feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RssFetchOutcome {
    /// Feed has not changed since the cached `ETag` or `Last-Modified` header (`304 Not Modified`).
    NotModified,
    /// Fresh feed XML payload alongside updated cache validators, if provided.
    Updated {
        /// Raw Atom XML document.
        xml: String,
        /// Optional updated HTTP `ETag`.
        etag: Option<String>,
    },
}

/// Extended conditional HTTP fetch result preserving both `ETag` and `Last-Modified` validators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionalRssResult {
    /// Server confirmed no changes (`304 Not Modified`).
    NotModified,
    /// Server returned updated XML with fresh HTTP cache headers.
    Updated {
        /// Raw Atom XML document.
        xml: String,
        /// Optional `ETag` header value.
        etag: Option<String>,
        /// Optional `Last-Modified` header value.
        last_modified: Option<String>,
    },
}

/// Target channel entry submitted to [`refresh_subscriptions_batched`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssChannelTarget {
    /// Channel identifier.
    pub channel_id: ChannelId,
    /// Cached channel display name used as fallback when feed `<author><name>` is absent.
    pub channel_name: String,
    /// Feed bucket to query (`Videos`, `Shorts`, or `Live`).
    pub feed_kind: FeedKind,
    /// Previously cached HTTP `ETag`, if any.
    pub etag: Option<String>,
    /// Previously cached HTTP `Last-Modified`, if any.
    pub last_modified: Option<String>,
}

/// Configuration for parallel batched conditional RSS subscription refreshes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssBatchConfig {
    /// Base feed endpoint URL (defaults to [`DEFAULT_RSS_BASE_URL`]).
    pub base_url: String,
    /// Maximum channels processed per batch wave before pausing briefly.
    pub batch_size: usize,
    /// Maximum concurrent HTTP worker threads within a batch.
    pub concurrency: usize,
    /// Maximum retry attempts on transient `429` or `5xx` responses.
    pub max_retries: u32,
    /// Initial exponential backoff duration before the first retry.
    pub base_backoff: Duration,
    /// Inter-batch pacing pause between waves.
    pub batch_pause: Duration,
}

impl Default for RssBatchConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_RSS_BASE_URL.to_owned(),
            batch_size: 40,
            concurrency: 8,
            max_retries: 2,
            base_backoff: Duration::from_millis(250),
            batch_pause: Duration::from_millis(100),
        }
    }
}

/// Incremental progress update reported after each channel finishes during a batch refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssBatchProgress {
    /// Number of channels processed so far.
    pub completed: usize,
    /// Total channels scheduled in this refresh run.
    pub total: usize,
    /// Channel that just finished.
    pub channel_id: ChannelId,
    /// Outcome kind for this channel.
    pub outcome: RssChannelRefreshStatus,
}

/// Per-channel status emitted inside [`RssBatchProgress`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RssChannelRefreshStatus {
    /// Feed returned `304 Not Modified`.
    NotModified,
    /// Feed returned fresh items.
    Updated {
        /// Number of parsed entries.
        item_count: usize,
    },
    /// Channel refresh failed after retries.
    Failed {
        /// Diagnostic error detail.
        error: String,
    },
}

/// Updated cache validators returned for a refreshed channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssValidatorUpdate {
    /// Refreshed channel identifier.
    pub channel_id: ChannelId,
    /// Updated `ETag` header, if sent by server.
    pub etag: Option<String>,
    /// Updated `Last-Modified` header, if sent by server.
    pub last_modified: Option<String>,
}

/// Aggregate result of [`refresh_subscriptions_batched`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RssBatchReport {
    /// Newly fetched feed items sorted newest-first by `published_unix`.
    pub items: Vec<FeedItem>,
    /// Updated `ETag` / `Last-Modified` validators for channels that returned fresh data.
    pub validators: Vec<RssValidatorUpdate>,
    /// Count of channels satisfied via HTTP `304 Not Modified`.
    pub not_modified_count: usize,
    /// Channels that failed alongside their error descriptions.
    pub failures: Vec<(ChannelId, String)>,
}

/// Maps a `UC...` channel ID and [`FeedKind`] to the appropriate RSS query string parameter.
///
/// For `Videos`, `Shorts`, and `Live`, uses YouTube's auto-playlist prefixes (`UULF`, `UUSH`,
/// `UULV`) when the channel ID begins with `UC`, falling back to `channel_id=` otherwise.
#[must_use]
pub fn build_rss_feed_url(base_url: &str, channel_id: &ChannelId, kind: FeedKind) -> String {
    let raw = channel_id.as_str();
    let sep = if base_url.contains('?') { '&' } else { '?' };
    if let Some(suffix) = raw.strip_prefix("UC") {
        let prefix = match kind {
            FeedKind::Videos => Some("UULF"),
            FeedKind::Shorts => Some("UUSH"),
            FeedKind::Live => Some("UULV"),
            FeedKind::Posts => None,
        };
        if let Some(pl_prefix) = prefix {
            return format!("{base_url}{sep}playlist_id={pl_prefix}{suffix}");
        }
    }
    format!("{base_url}{sep}channel_id={raw}")
}

/// Fetches a channel's Atom/RSS feed XML using conditional `If-None-Match` when `etag` is present.
///
/// # Errors
/// Returns [`ExtractError::Media`] on HTTP or network failure.
pub fn fetch_channel_rss_xml(
    channel_id: &ChannelId,
    etag: Option<&str>,
) -> Result<RssFetchOutcome, ExtractError> {
    let agent = ureq::Agent::new_with_defaults();
    let url = format!("{DEFAULT_RSS_BASE_URL}?channel_id={}", channel_id.as_str());
    match fetch_rss_conditional(&agent, &url, etag, None)? {
        ConditionalRssResult::NotModified => Ok(RssFetchOutcome::NotModified),
        ConditionalRssResult::Updated { xml, etag, .. } => {
            Ok(RssFetchOutcome::Updated { xml, etag })
        }
    }
}

/// Fetches an Atom/RSS URL using conditional `If-None-Match` and `If-Modified-Since` headers.
///
/// # Errors
/// Returns [`ExtractError::Media`] on HTTP or transport failure.
pub fn fetch_rss_conditional(
    agent: &ureq::Agent,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<ConditionalRssResult, ExtractError> {
    let mut req = agent.get(url);
    if let Some(tag) = etag
        && !tag.trim().is_empty()
    {
        req = req.header("If-None-Match", tag.trim());
    }
    if let Some(since) = last_modified
        && !since.trim().is_empty()
    {
        req = req.header("If-Modified-Since", since.trim());
    }

    let mut response = req.call().map_err(|err| match err {
        ureq::Error::StatusCode(404) => {
            ExtractError::Media(MediaError::NotFound(format!("rss feed not found: {url}")))
        }
        ureq::Error::StatusCode(429) => ExtractError::Media(MediaError::RateLimited(format!(
            "rss feed rate limited: {url}"
        ))),
        other => ExtractError::Media(MediaError::Network(other.to_string())),
    })?;

    if response.status().as_u16() == 304 {
        return Ok(ConditionalRssResult::NotModified);
    }

    let next_etag = response
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let next_last_modified = response
        .headers()
        .get("last-modified")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let xml = response
        .body_mut()
        .read_to_string()
        .map_err(|err| ExtractError::Media(MediaError::Network(err.to_string())))?;

    Ok(ConditionalRssResult::Updated {
        xml,
        etag: next_etag,
        last_modified: next_last_modified,
    })
}

/// Refreshes a list of subscription channels in parallel batches using conditional HTTP headers,
/// exponential backoff on transient errors, and incremental progress callbacks.
pub fn refresh_subscriptions_batched(
    agent: &ureq::Agent,
    targets: &[RssChannelTarget],
    config: &RssBatchConfig,
    mut on_progress: Option<&mut dyn FnMut(RssBatchProgress)>,
) -> RssBatchReport {
    let total = targets.len();
    if total == 0 {
        return RssBatchReport::default();
    }

    let batch_size = config.batch_size.max(1);
    let concurrency = config.concurrency.clamp(1, 16);
    let mut report = RssBatchReport::default();
    let mut completed = 0usize;

    for (batch_idx, batch) in targets.chunks(batch_size).enumerate() {
        if batch_idx > 0 && !config.batch_pause.is_zero() {
            thread::sleep(config.batch_pause);
        }

        let next_idx = Arc::new(Mutex::new(0usize));
        let batch_results: Arc<Mutex<Vec<SingleChannelRefresh>>> =
            Arc::new(Mutex::new(Vec::with_capacity(batch.len())));
        let workers = concurrency.min(batch.len());

        thread::scope(|scope| {
            for _ in 0..workers {
                let idx_ref = Arc::clone(&next_idx);
                let out_ref = Arc::clone(&batch_results);
                scope.spawn(move || {
                    loop {
                        let i = {
                            let Ok(mut cursor) = idx_ref.lock() else {
                                return;
                            };
                            if *cursor >= batch.len() {
                                return;
                            }
                            let current = *cursor;
                            *cursor += 1;
                            current
                        };

                        let result = refresh_one_channel(agent, &batch[i], config);
                        if let Ok(mut out) = out_ref.lock() {
                            out.push(result);
                        }
                    }
                });
            }
        });

        let results = match batch_results.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(_) => Vec::new(),
        };

        for single in results {
            completed += 1;
            let status = match single.result {
                Ok(SingleChannelOutcome::NotModified) => {
                    report.not_modified_count += 1;
                    RssChannelRefreshStatus::NotModified
                }
                Ok(SingleChannelOutcome::Updated {
                    items,
                    etag,
                    last_modified,
                }) => {
                    let count = items.len();
                    report.items.extend(items);
                    report.validators.push(RssValidatorUpdate {
                        channel_id: single.channel_id.clone(),
                        etag,
                        last_modified,
                    });
                    RssChannelRefreshStatus::Updated { item_count: count }
                }
                Err(err) => {
                    let msg = err.to_string();
                    report
                        .failures
                        .push((single.channel_id.clone(), msg.clone()));
                    RssChannelRefreshStatus::Failed { error: msg }
                }
            };

            if let Some(cb) = on_progress.as_deref_mut() {
                cb(RssBatchProgress {
                    completed,
                    total,
                    channel_id: single.channel_id,
                    outcome: status,
                });
            }
        }
    }

    report
        .items
        .sort_by_key(|a| std::cmp::Reverse(a.video.published_unix));
    report
}

struct SingleChannelRefresh {
    channel_id: ChannelId,
    result: Result<SingleChannelOutcome, ExtractError>,
}

enum SingleChannelOutcome {
    NotModified,
    Updated {
        items: Vec<FeedItem>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

fn refresh_one_channel(
    agent: &ureq::Agent,
    target: &RssChannelTarget,
    config: &RssBatchConfig,
) -> SingleChannelRefresh {
    let primary_url = build_rss_feed_url(&config.base_url, &target.channel_id, target.feed_kind);
    let fallback_url = format!(
        "{}{}channel_id={}",
        config.base_url,
        if config.base_url.contains('?') {
            '&'
        } else {
            '?'
        },
        target.channel_id.as_str()
    );

    let mut attempt = 0u32;
    let mut active_url = primary_url;
    let mut tried_fallback = active_url == fallback_url;

    let result = loop {
        match fetch_rss_conditional(
            agent,
            &active_url,
            target.etag.as_deref(),
            target.last_modified.as_deref(),
        ) {
            Ok(ConditionalRssResult::NotModified) => {
                break Ok(SingleChannelOutcome::NotModified);
            }
            Ok(ConditionalRssResult::Updated {
                xml,
                etag,
                last_modified,
            }) => {
                match parse_atom_feed(
                    &target.channel_id,
                    &target.channel_name,
                    target.feed_kind,
                    &xml,
                ) {
                    Ok(items) => {
                        break Ok(SingleChannelOutcome::Updated {
                            items,
                            etag,
                            last_modified,
                        });
                    }
                    Err(err) => break Err(err),
                }
            }
            Err(ExtractError::Media(MediaError::NotFound(_)))
                if !tried_fallback && target.feed_kind == FeedKind::Videos =>
            {
                tried_fallback = true;
                active_url = fallback_url.clone();
            }
            Err(ExtractError::Media(MediaError::NotFound(_)))
                if target.feed_kind != FeedKind::Videos =>
            {
                // Channels without Shorts or Live streams return 404 for UUSH/UULV playlists;
                // return an empty bucket instead of polluting Shorts/Live with regular uploads.
                break Ok(SingleChannelOutcome::Updated {
                    items: Vec::new(),
                    etag: None,
                    last_modified: None,
                });
            }
            Err(err) if is_retryable(&err) && attempt < config.max_retries => {
                let factor = 1u32.checked_shl(attempt).unwrap_or(1);
                let sleep_for = config.base_backoff.saturating_mul(factor);
                if !sleep_for.is_zero() {
                    thread::sleep(sleep_for);
                }
                attempt += 1;
            }
            Err(err) => break Err(err),
        }
    };

    SingleChannelRefresh {
        channel_id: target.channel_id.clone(),
        result,
    }
}

fn is_retryable(err: &ExtractError) -> bool {
    matches!(
        err,
        ExtractError::Media(MediaError::RateLimited(_) | MediaError::Network(_))
    )
}

/// Parses an Atom/RSS channel feed XML document into canonical [`FeedItem`] entries.
///
/// Extracts video ID, title, author name, RFC 3339 publish timestamp, thumbnail URL, and
/// `media:statistics` view count when present.
///
/// # Errors
/// Returns [`ExtractError::Xml`] on malformed XML input.
pub fn parse_atom_feed(
    channel_id: &ChannelId,
    channel_name: &str,
    feed_kind: FeedKind,
    xml: &str,
) -> Result<Vec<FeedItem>, ExtractError> {
    let mut reader = Reader::from_str(xml);
    let mut items = Vec::new();
    let mut state = AtomParserState::default();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let name = e.name().as_ref().to_owned();
                if name == "entry" {
                    state.begin_entry();
                } else if name == "author" {
                    state.in_author = true;
                } else {
                    if state.in_entry {
                        inspect_entry_attrs(
                            e,
                            &name,
                            &mut state.entry_thumbnail,
                            &mut state.entry_views,
                        );
                    }
                    state.current_tag = name;
                }
            }
            Ok(Event::Empty(ref e)) if state.in_entry => {
                let name = e.name().as_ref().to_owned();
                inspect_entry_attrs(e, &name, &mut state.entry_thumbnail, &mut state.entry_views);
            }
            Ok(Event::Text(ref e)) => {
                state.push_text(&e.xml10_content());
            }
            Ok(Event::CData(ref e)) => {
                state.push_text(&e.xml10_content());
            }
            Ok(Event::GeneralRef(ref e)) => {
                let resolved = resolve_xml_ref(e);
                state.push_text(&resolved);
            }
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let name = qname.as_ref();
                if name == "author" {
                    state.in_author = false;
                } else if name == "entry" && state.in_entry {
                    if let Some(item) = state.finish_entry(channel_id, channel_name, feed_kind) {
                        items.push(item);
                    }
                } else if state.current_tag == name {
                    state.current_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(ExtractError::Xml(err)),
            _ => {}
        }
    }

    Ok(items)
}

#[derive(Default)]
struct AtomParserState {
    in_entry: bool,
    in_author: bool,
    current_tag: String,
    feed_author_name: String,
    entry_video_id: String,
    entry_title: String,
    entry_author: String,
    entry_published: String,
    entry_thumbnail: Option<String>,
    entry_views: Option<u64>,
}

impl AtomParserState {
    fn begin_entry(&mut self) {
        self.in_entry = true;
        self.in_author = false;
        self.current_tag.clear();
        self.entry_video_id.clear();
        self.entry_title.clear();
        self.entry_author.clear();
        self.entry_published.clear();
        self.entry_thumbnail = None;
        self.entry_views = None;
    }

    fn push_text(&mut self, text: &str) {
        if !self.in_entry {
            if self.in_author && self.current_tag == "name" {
                self.feed_author_name.push_str(text);
            }
            return;
        }
        match self.current_tag.as_str() {
            "yt:videoId" => self.entry_video_id.push_str(text),
            "title" if !self.in_author => self.entry_title.push_str(text),
            "name" if self.in_author => self.entry_author.push_str(text),
            "published" => self.entry_published.push_str(text),
            _ => {}
        }
    }

    fn finish_entry(
        &mut self,
        channel_id: &ChannelId,
        channel_name: &str,
        feed_kind: FeedKind,
    ) -> Option<FeedItem> {
        self.in_entry = false;
        self.in_author = false;
        self.current_tag.clear();

        let id = VideoId::try_new(&self.entry_video_id).ok()?;
        let resolved_author = if !self.entry_author.trim().is_empty() {
            self.entry_author.trim().to_owned()
        } else if !self.feed_author_name.trim().is_empty() {
            self.feed_author_name.trim().to_owned()
        } else {
            channel_name.to_owned()
        };
        let published_unix = parse_rfc3339_unix(self.entry_published.trim());
        let thumb = self.entry_thumbnail.clone().or_else(|| {
            Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault.jpg",
                id.as_str()
            ))
        });

        Some(FeedItem {
            video: VideoSummary {
                id,
                title: self.entry_title.trim().to_owned(),
                channel_id: channel_id.clone(),
                channel_name: resolved_author,
                duration_secs: None,
                view_count: self.entry_views,
                published_unix,
                thumbnail_url: thumb,
                kind: feed_kind,
                is_live: matches!(feed_kind, FeedKind::Live),
                is_upcoming: false,
            },
            feed_kind,
        })
    }
}

fn inspect_entry_attrs(
    e: &quick_xml::events::BytesStart<'_>,
    tag_name: &str,
    thumbnail: &mut Option<String>,
    views: &mut Option<u64>,
) {
    if tag_name == "media:thumbnail" {
        if let Ok(Some(attr)) = e.try_get_attribute("url")
            && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
        {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                *thumbnail = Some(trimmed.to_owned());
            }
        }
    } else if tag_name == "media:statistics"
        && let Ok(Some(attr)) = e.try_get_attribute("views")
        && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
        && let Ok(count) = val.trim().parse::<u64>()
    {
        *views = Some(count);
    }
}

fn resolve_xml_ref(reference: &BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        return ch.to_string();
    }
    match reference.as_ref() {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        other => format!("&{other};"),
    }
}

/// Parses an RFC 3339 UTC/offset timestamp (`YYYY-MM-DDTHH:MM:SS+00:00` or `Z`) into Unix epoch
/// seconds without external datetime crates.
#[must_use]
pub fn parse_rfc3339_unix(input: &str) -> Option<i64> {
    let bytes = input.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b't')
    {
        return None;
    }
    let year: i64 = input.get(0..4)?.parse().ok()?;
    let month: u32 = input.get(5..7)?.parse().ok()?;
    let day: u32 = input.get(8..10)?.parse().ok()?;
    let hour: i64 = input.get(11..13)?.parse().ok()?;
    let minute: i64 = input.get(14..16)?.parse().ok()?;
    let second: i64 = input.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    // Parse optional fractional seconds and timezone offset (`Z`, `+HH:MM`, `-HH:MM`).
    let rest = input.get(19..)?;
    let tz_part = if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        after_dot.get(digits..)?
    } else {
        rest
    };

    let offset_secs: i64 = if tz_part.eq_ignore_ascii_case("Z") {
        0
    } else if tz_part.len() >= 6 && (tz_part.starts_with('+') || tz_part.starts_with('-')) {
        let sign = if tz_part.starts_with('-') { -1 } else { 1 };
        let tz_h: i64 = tz_part.get(1..3)?.parse().ok()?;
        let tz_m: i64 = tz_part.get(4..6)?.parse().ok()?;
        sign * (tz_h * 3600 + tz_m * 60)
    } else {
        return None;
    };

    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset_secs)
}

/// Howard Hinnant's civil-from-days inverse formula returning days since 1970-01-01.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
