//! Opt-in Return YouTube Dislike statistics client (disabled by default).

use std::time::Duration;

use ecclesia_tube_core::{DislikeStats, MediaError, VideoId};
use serde::Deserialize;

use crate::EnrichError;
use crate::cache::TtlCache;

/// Default Return YouTube Dislike API base URL.
pub const DEFAULT_DISLIKE_API_BASE_URL: &str = "https://returnyoutubedislikeapi.com";

/// Default TTL for locally cached dislike estimates (30 minutes).
const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(30 * 60);

/// Default maximum cached dislike entries.
const DEFAULT_CACHE_CAPACITY: usize = 512;

/// Opt-in community dislike statistics client.
#[derive(Debug)]
pub struct DislikeClient {
    base_url: String,
    agent: ureq::Agent,
    cache: TtlCache<String, DislikeStats>,
}

impl DislikeClient {
    /// Creates a dislike statistics client targeting `base_url` with `agent`.
    #[must_use]
    pub fn new(base_url: impl Into<String>, agent: ureq::Agent) -> Self {
        Self {
            base_url: base_url.into(),
            agent,
            cache: TtlCache::new(DEFAULT_CACHE_TTL, DEFAULT_CACHE_CAPACITY),
        }
    }

    /// Clears all locally cached dislike entries.
    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    /// Fetches estimated like/dislike statistics for `video_id`.
    ///
    /// # Errors
    /// Returns [`EnrichError::Network`] or [`EnrichError::Parse`] on request failure.
    pub fn fetch_stats(&self, video_id: &VideoId) -> Result<Option<DislikeStats>, EnrichError> {
        let key = video_id.as_str().to_owned();
        if let Some(cached) = self.cache.get(&key) {
            return Ok(Some(cached));
        }

        let base = self.base_url.trim_end_matches('/');
        let url = format!("{base}/votes?videoId={}", video_id.as_str());
        let mut response = match self.agent.get(&url).call() {
            Ok(resp) => resp,
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            Err(err) => return Err(EnrichError::Network(err.to_string())),
        };

        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|err| EnrichError::Network(err.to_string()))?;
        let stats = parse_dislike_response(&body)?;
        self.cache.insert(key, stats);
        Ok(Some(stats))
    }

    /// Fetches dislike stats and converts errors into [`MediaError`].
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or parse error.
    pub fn fetch_stats_media(
        &self,
        video_id: &VideoId,
    ) -> Result<Option<DislikeStats>, MediaError> {
        self.fetch_stats(video_id)
            .map_err(EnrichError::into_media_error)
    }
}

#[derive(Debug, Deserialize)]
struct WireDislikeResponse {
    #[serde(default)]
    likes: u64,
    #[serde(default)]
    dislikes: u64,
    rating: Option<f32>,
}

/// Parses a Return YouTube Dislike `/votes` JSON document into [`DislikeStats`].
///
/// # Errors
/// Returns [`EnrichError::Parse`] if JSON decoding fails.
pub fn parse_dislike_response(json: &str) -> Result<DislikeStats, EnrichError> {
    let wire: WireDislikeResponse = serde_json::from_str(json)?;
    let rating = wire
        .rating
        .filter(|r| r.is_finite() && (0.0..=5.0).contains(r));
    Ok(DislikeStats {
        likes: wire.likes,
        dislikes: wire.dislikes,
        rating,
    })
}

/// Computes the percentage of likes (`0.0..=100.0`) from `stats`, returning `None` when total
/// votes are zero.
#[must_use]
pub fn like_ratio_percent(stats: &DislikeStats) -> Option<f32> {
    let total = stats.likes.saturating_add(stats.dislikes);
    if total == 0 {
        return None;
    }
    Some(((stats.likes as f64 / total as f64) * 100.0) as f32)
}
