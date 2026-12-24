//! Privacy-preserving k-anonymity DeArrow branding client for feed cards and Watch stage.

use std::collections::HashMap;
use std::time::Duration;

use ecclesia_tube_core::{DeArrowBranding, EnrichmentSettings, MediaError, VideoId};
use serde::{Deserialize, Serialize};

use crate::EnrichError;
use crate::cache::TtlCache;
use crate::sponsorblock::video_hash_prefix;

/// Default DeArrow branding API base URL.
pub const DEFAULT_DEARROW_API_BASE_URL: &str = "https://sponsor.ajay.app";

/// Default DeArrow thumbnail generator service base URL.
pub const DEFAULT_DEARROW_THUMB_BASE_URL: &str = "https://dearrow-thumb.ajay.app";

/// Default TTL for locally cached DeArrow branding records (30 minutes).
const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(30 * 60);

/// Default maximum cached video branding entries.
const DEFAULT_CACHE_CAPACITY: usize = 1_024;

/// Controls whether UI surfaces display DeArrow replacements or the uploader's originals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeArrowDisplayMode {
    /// Display crowdsourced DeArrow title and/or thumbnail when available.
    #[default]
    UseCrowdsourced,
    /// Temporarily revert to the uploader's original title and thumbnail.
    ShowOriginal,
}

impl DeArrowDisplayMode {
    /// Returns the opposite display mode for a single-click UI toggle.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::UseCrowdsourced => Self::ShowOriginal,
            Self::ShowOriginal => Self::UseCrowdsourced,
        }
    }
}

/// Which DeArrow replacement surfaces are active according to user settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeArrowScope {
    /// Neither titles nor thumbnails are replaced.
    #[default]
    Disabled,
    /// Only titles are replaced with crowdsourced titles.
    TitlesOnly,
    /// Only thumbnails are replaced with crowdsourced frames.
    ThumbnailsOnly,
    /// Both titles and thumbnails are replaced.
    TitlesAndThumbnails,
}

impl DeArrowScope {
    /// Derives the active scope from [`EnrichmentSettings`].
    #[must_use]
    pub const fn from_settings(settings: &EnrichmentSettings) -> Self {
        match (
            settings.dearrow_titles_enabled,
            settings.dearrow_thumbnails_enabled,
        ) {
            (true, true) => Self::TitlesAndThumbnails,
            (true, false) => Self::TitlesOnly,
            (false, true) => Self::ThumbnailsOnly,
            (false, false) => Self::Disabled,
        }
    }

    /// Returns `true` when title replacements are enabled.
    #[must_use]
    pub const fn replaces_titles(self) -> bool {
        matches!(self, Self::TitlesOnly | Self::TitlesAndThumbnails)
    }

    /// Returns `true` when thumbnail replacements are enabled.
    #[must_use]
    pub const fn replaces_thumbnails(self) -> bool {
        matches!(self, Self::ThumbnailsOnly | Self::TitlesAndThumbnails)
    }
}

/// Consistent resolved video title and thumbnail presentation shared by feed cards and Watch stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedVideoBranding {
    /// Video identifier.
    pub video_id: VideoId,
    /// Active display mode (`UseCrowdsourced` or `ShowOriginal`).
    pub mode: DeArrowDisplayMode,
    /// Original uploader title.
    pub original_title: String,
    /// Original uploader thumbnail URL, if any.
    pub original_thumbnail_url: Option<String>,
    /// Optional crowdsourced DeArrow branding record.
    pub dearrow: Option<DeArrowBranding>,
    /// Which replacement surfaces are permitted by user settings.
    pub scope: DeArrowScope,
}

impl ResolvedVideoBranding {
    /// Builds a resolved branding presentation consistent across cards and Watch views.
    #[must_use]
    pub fn new(
        video_id: VideoId,
        original_title: impl Into<String>,
        original_thumbnail_url: Option<String>,
        dearrow: Option<DeArrowBranding>,
        mode: DeArrowDisplayMode,
        scope: DeArrowScope,
    ) -> Self {
        Self {
            video_id,
            mode,
            original_title: original_title.into(),
            original_thumbnail_url,
            dearrow,
            scope,
        }
    }

    /// Returns the effective title that should be displayed right now.
    #[must_use]
    pub fn effective_title(&self) -> &str {
        if self.mode == DeArrowDisplayMode::UseCrowdsourced
            && self.scope.replaces_titles()
            && let Some(ref branding) = self.dearrow
            && !branding.original_title_preferred
            && let Some(ref title) = branding.title
            && !title.trim().is_empty()
        {
            return title.as_str();
        }
        &self.original_title
    }

    /// Returns the effective thumbnail URL that should be displayed right now.
    #[must_use]
    pub fn effective_thumbnail_url(&self) -> Option<&str> {
        if self.mode == DeArrowDisplayMode::UseCrowdsourced
            && self.scope.replaces_thumbnails()
            && let Some(ref branding) = self.dearrow
            && let Some(ref url) = branding.thumbnail_url
            && !url.trim().is_empty()
        {
            return Some(url.as_str());
        }
        self.original_thumbnail_url.as_deref()
    }

    /// Returns `true` if a DeArrow replacement is available to toggle between original and clean.
    #[must_use]
    pub fn has_replacement(&self) -> bool {
        self.dearrow.as_ref().is_some_and(|b| {
            (self.scope.replaces_titles() && !b.original_title_preferred && b.title.is_some())
                || (self.scope.replaces_thumbnails() && b.thumbnail_url.is_some())
        })
    }

    /// Toggles between crowdsourced DeArrow branding and original uploader branding.
    pub fn toggle_mode(&mut self) {
        self.mode = self.mode.toggled();
    }
}

/// Privacy-preserving 4-hex SHA-256 prefix DeArrow branding client with local TTL cache.
#[derive(Debug)]
pub struct DeArrowClient {
    api_base_url: String,
    thumb_base_url: String,
    agent: ureq::Agent,
    cache: TtlCache<String, Option<DeArrowBranding>>,
}

impl DeArrowClient {
    /// Creates a DeArrow client using custom API and thumbnail generator base URLs.
    #[must_use]
    pub fn new(
        api_base_url: impl Into<String>,
        thumb_base_url: impl Into<String>,
        agent: ureq::Agent,
    ) -> Self {
        Self {
            api_base_url: api_base_url.into(),
            thumb_base_url: thumb_base_url.into(),
            agent,
            cache: TtlCache::new(DEFAULT_CACHE_TTL, DEFAULT_CACHE_CAPACITY),
        }
    }

    /// Clears all locally cached DeArrow branding records.
    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    /// Fetches crowdsourced branding metadata for `video_id` using its 4-hex SHA-256 prefix.
    ///
    /// Returns `Ok(None)` when no branding submission exists (HTTP 404 or missing key).
    ///
    /// # Errors
    /// Returns [`EnrichError::Network`] or [`EnrichError::Parse`] on transport or JSON failure.
    pub fn fetch_branding(
        &self,
        video_id: &VideoId,
    ) -> Result<Option<DeArrowBranding>, EnrichError> {
        let key = video_id.as_str().to_owned();
        if let Some(cached) = self.cache.get(&key) {
            return Ok(cached);
        }

        let prefix = video_hash_prefix(video_id);
        let base = self.api_base_url.trim_end_matches('/');
        let url = format!("{base}/api/branding/{prefix}");

        let mut response = match self.agent.get(&url).call() {
            Ok(resp) => resp,
            Err(ureq::Error::StatusCode(404)) => {
                self.cache.insert(key, None);
                return Ok(None);
            }
            Err(err) => return Err(EnrichError::Network(err.to_string())),
        };

        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|err| EnrichError::Network(err.to_string()))?;
        let branding = parse_dearrow_prefix_response(&body, video_id, &self.thumb_base_url)?;
        self.cache.insert(key, branding.clone());
        Ok(branding)
    }

    /// Fetches branding and maps errors into [`MediaError`].
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parse error.
    pub fn fetch_branding_media(
        &self,
        video_id: &VideoId,
    ) -> Result<Option<DeArrowBranding>, MediaError> {
        self.fetch_branding(video_id)
            .map_err(EnrichError::into_media_error)
    }

    /// Fetches crowdsourced DeArrow branding for a batch of feed or search cards in parallel,
    /// serving local TTL cache hits immediately and deduplicating network queries by 4-hex SHA-256
    /// hash prefix.
    ///
    /// Individual network errors or 404 misses are skipped cleanly so a single failing lookup never
    /// blocks other cards in the batch.
    #[must_use]
    pub fn fetch_dearrow_batch(&self, video_ids: &[VideoId]) -> HashMap<VideoId, DeArrowBranding> {
        const MAX_BATCH_CONCURRENCY: usize = 6;

        let mut results: HashMap<VideoId, DeArrowBranding> = HashMap::new();
        let mut by_prefix: HashMap<String, Vec<VideoId>> = HashMap::new();

        for vid in video_ids {
            if let Some(cached_opt) = self.cache.get(vid.as_str()) {
                if let Some(branding) = cached_opt {
                    results.insert(vid.clone(), branding);
                }
                continue;
            }
            let prefix = video_hash_prefix(vid);
            let bucket = by_prefix.entry(prefix).or_default();
            if !bucket.iter().any(|existing| existing == vid) {
                bucket.push(vid.clone());
            }
        }

        if by_prefix.is_empty() {
            return results;
        }

        let work: Vec<(String, Vec<VideoId>)> = by_prefix.into_iter().collect();
        for chunk in work.chunks(MAX_BATCH_CONCURRENCY) {
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(chunk.len());
                for (prefix, ids) in chunk {
                    handles.push(scope.spawn(move || self.fetch_prefix_bucket(prefix, ids)));
                }
                for handle in handles {
                    if let Ok(found) = handle.join() {
                        results.extend(found);
                    }
                }
            });
        }

        results
    }

    fn fetch_prefix_bucket(
        &self,
        prefix: &str,
        ids: &[VideoId],
    ) -> Vec<(VideoId, DeArrowBranding)> {
        let base = self.api_base_url.trim_end_matches('/');
        let url = format!("{base}/api/branding/{prefix}");

        let mut response = match self.agent.get(&url).call() {
            Ok(resp) => resp,
            Err(ureq::Error::StatusCode(404)) => {
                for vid in ids {
                    self.cache.insert(vid.as_str().to_owned(), None);
                }
                return Vec::new();
            }
            Err(_) => return Vec::new(),
        };

        let Ok(body) = response.body_mut().read_to_string() else {
            return Vec::new();
        };
        let Ok(map) = serde_json::from_str::<HashMap<String, WireDeArrowVideo>>(&body) else {
            return Vec::new();
        };

        let mut out = Vec::new();
        for vid in ids {
            let branding = map
                .get(vid.as_str())
                .and_then(|entry| build_branding_from_wire(entry, vid, &self.thumb_base_url));
            self.cache.insert(vid.as_str().to_owned(), branding.clone());
            if let Some(item) = branding {
                out.push((vid.clone(), item));
            }
        }
        out
    }
}

#[derive(Debug, Deserialize)]
struct WireDeArrowVideo {
    #[serde(default)]
    titles: Vec<WireDeArrowTitle>,
    #[serde(default)]
    thumbnails: Vec<WireDeArrowThumbnail>,
    #[serde(rename = "randomTime")]
    random_time: Option<f64>,
    #[serde(rename = "videoDuration")]
    video_duration: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct WireDeArrowTitle {
    title: String,
    #[serde(default)]
    original: bool,
    #[serde(default)]
    votes: i32,
    #[serde(default)]
    locked: bool,
}

#[derive(Debug, Deserialize)]
struct WireDeArrowThumbnail {
    timestamp: Option<f64>,
    #[serde(default)]
    original: bool,
    #[serde(default)]
    votes: i32,
    #[serde(default)]
    locked: bool,
}

/// Parses a DeArrow hash-prefix JSON map and extracts branding for `video_id`.
///
/// # Errors
/// Returns [`EnrichError::Parse`] if JSON deserialization fails.
pub fn parse_dearrow_prefix_response(
    json: &str,
    video_id: &VideoId,
    thumb_base_url: &str,
) -> Result<Option<DeArrowBranding>, EnrichError> {
    let map: HashMap<String, WireDeArrowVideo> = serde_json::from_str(json)?;
    let Some(entry) = map.get(video_id.as_str()) else {
        return Ok(None);
    };
    Ok(build_branding_from_wire(entry, video_id, thumb_base_url))
}

fn build_branding_from_wire(
    entry: &WireDeArrowVideo,
    video_id: &VideoId,
    thumb_base_url: &str,
) -> Option<DeArrowBranding> {
    let best_title = entry
        .titles
        .iter()
        .filter(|t| t.votes >= 0 || t.locked)
        .max_by_key(|t| (t.locked, t.votes));

    let (title, original_title_preferred) = match best_title {
        Some(t) if t.original => (None, true),
        Some(t) => {
            let cleaned = clean_dearrow_title(&t.title);
            if cleaned.is_empty() {
                (None, false)
            } else {
                (Some(cleaned), false)
            }
        }
        None => (None, false),
    };

    let best_thumb = entry
        .thumbnails
        .iter()
        .filter(|t| t.votes >= 0 || t.locked)
        .max_by_key(|t| (t.locked, t.votes));

    let thumb_base = thumb_base_url.trim_end_matches('/');
    let thumbnail_url = match best_thumb {
        Some(t) if t.original => None,
        Some(t) => t
            .timestamp
            .filter(|ts| ts.is_finite() && *ts >= 0.0)
            .map(|ts| {
                format!(
                    "{thumb_base}/api/v1/getThumbnail?videoID={}&time={ts:.2}",
                    video_id.as_str()
                )
            }),
        None => entry
            .random_time
            .zip(entry.video_duration)
            .filter(|(frac, dur)| frac.is_finite() && dur.is_finite() && *frac >= 0.0 && *dur > 0.0)
            .map(|(frac, dur)| {
                let ts = (frac * dur).clamp(0.0, dur);
                format!(
                    "{thumb_base}/api/v1/getThumbnail?videoID={}&time={ts:.2}",
                    video_id.as_str()
                )
            }),
    };

    if title.is_none() && thumbnail_url.is_none() && !original_title_preferred {
        return None;
    }

    Some(DeArrowBranding {
        video_id: video_id.clone(),
        title,
        thumbnail_url,
        original_title_preferred,
    })
}

/// Removes DeArrow formatting markers (`>` auto-case escape) and trims excess whitespace.
fn clean_dearrow_title(raw: &str) -> String {
    raw.split_whitespace()
        .map(|word| word.strip_prefix('>').unwrap_or(word))
        .collect::<Vec<_>>()
        .join(" ")
}
