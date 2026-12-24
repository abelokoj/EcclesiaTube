//! Privacy-preserving k-anonymity SponsorBlock client and playback skip state machine.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ecclesia_tube_core::{
    ChannelId, EnrichmentSettings, MediaError, SponsorAction, SponsorCategory, SponsorSegment,
    SponsorVoteKind, VideoId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::EnrichError;
use crate::cache::TtlCache;

/// Default SHA-256 hex prefix length used for k-anonymity SponsorBlock and DeArrow queries.
pub const HASH_PREFIX_HEX_LEN: usize = 4;

/// Maximum gap in seconds between adjacent auto-skip segments that are coalesced into one jump.
const COALESCE_GAP_SECS: f64 = 0.15;

/// Default TTL for locally cached SponsorBlock lookups (15 minutes).
const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// Default maximum cached video entries per SponsorBlock client.
const DEFAULT_CACHE_CAPACITY: usize = 512;

/// Computes the lowercase 4-hex-character SHA-256 prefix of `video_id` for k-anonymity lookups.
#[must_use]
pub fn video_hash_prefix(video_id: &VideoId) -> String {
    let digest = Sha256::digest(video_id.as_str().as_bytes());
    format!("{:02x}{:02x}", digest[0], digest[1])
}

/// Crowd-sourced chapter segment returned by SponsorBlock (`category = "chapter"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SponsorChapterSegment {
    /// Segment UUID assigned by SponsorBlock.
    pub uuid: String,
    /// Chapter title from the segment description.
    pub title: String,
    /// Start timestamp in seconds.
    pub start_secs: f64,
    /// End timestamp in seconds.
    pub end_secs: f64,
    /// Community vote score.
    pub votes: i32,
}

/// Complete SponsorBlock response bundle for a single video.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SponsorVideoData {
    /// Standard skip/mute/overlay/highlight segments.
    pub segments: Vec<SponsorSegment>,
    /// Crowd-sourced chapter segments (`category = "chapter"`).
    pub chapters: Vec<SponsorChapterSegment>,
}

/// Record of the most recent skip executed by [`SponsorPlaybackTracker`], enabling one-click unskip.
#[derive(Debug, Clone, PartialEq)]
pub struct SkippedSegmentRecord {
    /// UUID of the skipped segment.
    pub uuid: String,
    /// Category of the skipped segment.
    pub category: SponsorCategory,
    /// Playback position prior to skipping (where unskip returns).
    pub previous_position_secs: f64,
    /// Target timestamp jumped to when skipping.
    pub skipped_to_secs: f64,
}

/// Action recommended by [`SponsorPlaybackTracker::evaluate`] at the current playback timestamp.
#[derive(Debug, Clone, PartialEq)]
pub enum SponsorDecision {
    /// No active segment requires action at this position.
    None,
    /// Automatically jump to `target_secs` and display an unskip toast.
    AutoSkip {
        /// Primary segment triggering the skip.
        segment: SponsorSegment,
        /// Target playback timestamp after coalescing adjacent auto-skip segments.
        target_secs: f64,
    },
    /// Show an interactive skip prompt button allowing the user to jump to `target_secs`.
    PromptToSkip {
        /// Active segment.
        segment: SponsorSegment,
        /// Target playback timestamp if accepted.
        target_secs: f64,
    },
    /// Mute playback audio while inside `segment`.
    MuteAudio {
        /// Active segment being muted.
        segment: SponsorSegment,
    },
    /// Segment is highlighted on the seekbar only; playback continues undisturbed.
    OverlayOnly {
        /// Active segment.
        segment: SponsorSegment,
    },
}

/// Action type attached to a community SponsorBlock segment submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SponsorSubmissionAction {
    /// Segment should be skipped during playback (`actionType = "skip"`).
    #[default]
    Skip,
    /// Segment should be muted during playback (`actionType = "mute"`).
    Mute,
    /// Single-point highlight timestamp (`actionType = "poi"`).
    Poi,
    /// Crowd-sourced chapter boundary (`actionType = "chapter"`).
    Chapter,
}

impl SponsorSubmissionAction {
    /// Returns the wire `actionType` identifier accepted by the SponsorBlock REST API.
    #[must_use]
    pub const fn api_key(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Mute => "mute",
            Self::Poi => "poi",
            Self::Chapter => "chapter",
        }
    }
}

/// Request payload for submitting a new segment to a SponsorBlock server (strictly opt-in).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SponsorSegmentSubmission {
    /// Target YouTube video identifier.
    pub video_id: VideoId,
    /// Segment start timestamp in seconds.
    pub start_secs: f64,
    /// Segment end timestamp in seconds (must equal or exceed `start_secs`).
    pub end_secs: f64,
    /// Segment category (for example [`SponsorCategory::Sponsor`]).
    pub category: SponsorCategory,
    /// Segment playback action type (`skip`, `mute`, `poi`, or `chapter`).
    pub action_type: SponsorSubmissionAction,
    /// Optional chapter description (used for `chapter` submissions).
    pub description: Option<String>,
    /// Optional total video duration in seconds reported to improve server validation.
    pub video_duration_secs: Option<f64>,
}

/// Privacy-preserving k-anonymity SponsorBlock HTTP client with local TTL cache.
#[derive(Debug)]
pub struct SponsorBlockClient {
    base_url: String,
    agent: ureq::Agent,
    cache: TtlCache<String, SponsorVideoData>,
}

impl SponsorBlockClient {
    /// Creates a SponsorBlock client targeting `base_url` with `agent`.
    #[must_use]
    pub fn new(base_url: impl Into<String>, agent: ureq::Agent) -> Self {
        Self {
            base_url: base_url.into(),
            agent,
            cache: TtlCache::new(DEFAULT_CACHE_TTL, DEFAULT_CACHE_CAPACITY),
        }
    }

    /// Creates a SponsorBlock client with a custom cache TTL.
    #[must_use]
    pub fn with_cache_ttl(mut self, ttl: Duration) -> Self {
        self.cache = TtlCache::new(ttl, DEFAULT_CACHE_CAPACITY);
        self
    }

    /// Returns the configured base URL.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Clears all locally cached SponsorBlock entries.
    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    /// Queries the k-anonymity hash-prefix endpoint and returns raw JSON for `video_id`'s prefix.
    ///
    /// # Errors
    /// Returns [`EnrichError::Network`] or [`EnrichError::Parse`] on failure.
    pub fn fetch_prefix_raw_json(
        &self,
        video_id: &VideoId,
    ) -> Result<serde_json::Value, EnrichError> {
        let prefix = video_hash_prefix(video_id);
        let url = self.build_prefix_url(&prefix, SponsorCategory::ALL.as_slice(), true);
        let mut response = match self.agent.get(&url).call() {
            Ok(resp) => resp,
            Err(ureq::Error::StatusCode(404)) => return Ok(serde_json::json!([])),
            Err(err) => return Err(EnrichError::Network(err.to_string())),
        };
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|err| EnrichError::Network(err.to_string()))?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Fetches all SponsorBlock segments (including chapters) for `video_id` using its 4-hex
    /// SHA-256 prefix, filtering to exact `video_id` locally and caching the result.
    ///
    /// # Errors
    /// Returns [`EnrichError::Network`] or [`EnrichError::Parse`] on transport or schema error.
    pub fn fetch_video_data(
        &self,
        video_id: &VideoId,
        categories: &[SponsorCategory],
    ) -> Result<SponsorVideoData, EnrichError> {
        let requested_keys = build_category_filter(categories);
        let cache_key = format!("{}:{}", video_id.as_str(), requested_keys.join(","));
        if let Some(cached) = self.cache.get(&cache_key) {
            return Ok(cached);
        }

        let prefix = video_hash_prefix(video_id);
        let url = self.build_prefix_url(&prefix, categories, true);
        let mut response = match self.agent.get(&url).call() {
            Ok(resp) => resp,
            Err(ureq::Error::StatusCode(404)) => {
                let empty = SponsorVideoData::default();
                self.cache.insert(cache_key, empty.clone());
                return Ok(empty);
            }
            Err(err) => return Err(EnrichError::Network(err.to_string())),
        };

        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|err| EnrichError::Network(err.to_string()))?;
        let parsed = parse_prefix_response(&body, video_id, categories)?;
        self.cache.insert(cache_key, parsed.clone());
        Ok(parsed)
    }

    /// Fetches only standard [`SponsorSegment`] entries matching `categories`.
    ///
    /// # Errors
    /// Returns [`MediaError`] on network or response parse failure.
    pub fn fetch_segments(
        &self,
        video_id: &VideoId,
        categories: &[SponsorCategory],
    ) -> Result<Vec<SponsorSegment>, MediaError> {
        self.fetch_video_data(video_id, categories)
            .map(|bundle| bundle.segments)
            .map_err(EnrichError::into_media_error)
    }

    /// Submits a new segment to the configured SponsorBlock server (`POST /api/skipSegments`).
    ///
    /// Returns the newly assigned segment UUID on success and clears the local cache so the
    /// submitted segment appears on subsequent lookups.
    ///
    /// # Errors
    /// Returns [`EnrichError::Format`] if timestamps or `user_id` are invalid, or
    /// [`EnrichError::Network`] / [`EnrichError::Parse`] on request failure.
    pub fn submit_segment(
        &self,
        user_id: &str,
        submission: &SponsorSegmentSubmission,
    ) -> Result<String, EnrichError> {
        let uid = user_id.trim();
        if uid.len() < 16 {
            return Err(EnrichError::Format(
                "SponsorBlock submission requires a private user_id of at least 16 characters"
                    .to_owned(),
            ));
        }
        if !submission.start_secs.is_finite()
            || !submission.end_secs.is_finite()
            || submission.start_secs < 0.0
            || submission.end_secs < submission.start_secs
        {
            return Err(EnrichError::Format(
                "segment timestamps must be finite with 0 <= start_secs <= end_secs".to_owned(),
            ));
        }

        let category_str = if submission.action_type == SponsorSubmissionAction::Chapter {
            "chapter"
        } else {
            submission.category.api_key()
        };
        let mut segment_obj = serde_json::json!({
            "segment": [submission.start_secs, submission.end_secs],
            "category": category_str,
            "actionType": submission.action_type.api_key(),
        });
        if let Some(desc) = submission
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(map) = segment_obj.as_object_mut()
        {
            map.insert(
                "description".to_owned(),
                serde_json::Value::String(desc.to_owned()),
            );
        }

        let mut body = serde_json::json!({
            "videoID": submission.video_id.as_str(),
            "userID": uid,
            "userAgent": "EcclesiaTube/0.1",
            "segments": [segment_obj],
        });
        if let Some(dur) = submission
            .video_duration_secs
            .filter(|d| d.is_finite() && *d > 0.0)
            && let Some(map) = body.as_object_mut()
        {
            map.insert("videoDuration".to_owned(), serde_json::json!(dur));
        }

        let payload = serde_json::to_vec(&body)?;
        let base = self.base_url.trim_end_matches('/');
        let url = format!("{base}/api/skipSegments");
        let mut resp = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .send(payload.as_slice())
            .map_err(|err| EnrichError::Network(format!("submit segment failed: {err}")))?;

        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|err| EnrichError::Network(err.to_string()))?;
        self.cache.clear();

        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(uuid) = val
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|item| item.get("UUID"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Ok(uuid.to_owned());
        }

        Ok(text.trim().to_owned())
    }

    /// Casts an upvote, downvote, or vote undo on an existing SponsorBlock segment
    /// (`POST /api/voteOnSponsorTime`).
    ///
    /// # Errors
    /// Returns [`EnrichError::Format`] if `user_id` or `segment_uuid` is empty, or
    /// [`EnrichError::Network`] on HTTP failure.
    pub fn vote_segment(
        &self,
        user_id: &str,
        segment_uuid: &str,
        vote: SponsorVoteKind,
    ) -> Result<(), EnrichError> {
        let uid = user_id.trim();
        let uuid = segment_uuid.trim();
        if uid.len() < 16 {
            return Err(EnrichError::Format(
                "SponsorBlock voting requires a private user_id of at least 16 characters"
                    .to_owned(),
            ));
        }
        if uuid.is_empty() {
            return Err(EnrichError::Format(
                "segment_uuid must not be empty".to_owned(),
            ));
        }

        let base = self.base_url.trim_end_matches('/');
        let url = format!(
            "{base}/api/voteOnSponsorTime?UUID={}&userID={}&type={}",
            percent_encode_query(uuid),
            percent_encode_query(uid),
            vote.api_type()
        );
        self.agent
            .post(&url)
            .send_empty()
            .map_err(|err| EnrichError::Network(format!("vote segment failed: {err}")))?;
        Ok(())
    }

    fn build_prefix_url(
        &self,
        prefix: &str,
        categories: &[SponsorCategory],
        include_chapters: bool,
    ) -> String {
        let base = self.base_url.trim_end_matches('/');
        let mut query = format!("{base}/api/skipSegments/{prefix}?");
        let effective = if categories.is_empty() {
            SponsorCategory::ALL.as_slice()
        } else {
            categories
        };
        for (idx, cat) in effective.iter().enumerate() {
            if idx > 0 {
                query.push('&');
            }
            query.push_str("category=");
            query.push_str(cat.api_key());
        }
        if include_chapters {
            query.push_str("&category=chapter");
        }
        query.push_str("&actionType=skip&actionType=mute&actionType=poi&actionType=chapter");
        query
    }
}

/// Stateful per-video SponsorBlock playback evaluator supporting skip, prompt, mute, overlay,
/// per-channel exclusions, unskip, and reskip.
#[derive(Debug, Clone)]
pub struct SponsorPlaybackTracker {
    segments: Vec<SponsorSegment>,
    actions: HashMap<SponsorCategory, SponsorAction>,
    excluded_channels: HashSet<String>,
    skipped_uuids: HashSet<String>,
    unskipped_uuids: HashSet<String>,
    last_skip: Option<SkippedSegmentRecord>,
}

impl SponsorPlaybackTracker {
    /// Creates a tracker configured from [`EnrichmentSettings`] for a video's `segments`.
    #[must_use]
    pub fn from_settings(settings: &EnrichmentSettings, mut segments: Vec<SponsorSegment>) -> Self {
        let min_secs = f64::from(settings.sponsorblock_min_segment_ms) / 1000.0;
        segments.retain(|seg| {
            seg.category == SponsorCategory::PoiHighlight
                || (seg.end_secs - seg.start_secs) >= min_secs
        });
        segments.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
        let mut actions = HashMap::new();
        for rule in &settings.sponsor_rules {
            actions.insert(rule.category, rule.action);
        }
        let excluded_channels = settings
            .excluded_channels
            .iter()
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty())
            .collect();
        Self {
            segments,
            actions,
            excluded_channels,
            skipped_uuids: HashSet::new(),
            unskipped_uuids: HashSet::new(),
            last_skip: None,
        }
    }

    /// Replaces the tracked segment list for a newly loaded video and resets skip/unskip history.
    pub fn reset_for_video(&mut self, mut segments: Vec<SponsorSegment>) {
        segments.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
        self.segments = segments;
        self.skipped_uuids.clear();
        self.unskipped_uuids.clear();
        self.last_skip = None;
    }

    /// Returns `true` if `channel_id` is excluded from SponsorBlock actions.
    #[must_use]
    pub fn is_channel_excluded(&self, channel_id: Option<&ChannelId>) -> bool {
        channel_id.is_some_and(|id| self.excluded_channels.contains(id.as_str()))
    }

    /// Returns all segments tracked for the current video.
    #[must_use]
    pub fn segments(&self) -> &[SponsorSegment] {
        &self.segments
    }

    /// Returns the highlight point-of-interest timestamp, if one was reported for this video.
    #[must_use]
    pub fn highlight_timestamp(&self) -> Option<f64> {
        self.segments
            .iter()
            .find(|seg| seg.category == SponsorCategory::PoiHighlight)
            .map(|seg| seg.start_secs)
    }

    /// Returns the most recent skipped segment record, if an unskip is currently available.
    #[must_use]
    pub fn last_skip(&self) -> Option<&SkippedSegmentRecord> {
        self.last_skip.as_ref()
    }

    /// Evaluates what action (if any) applies at `position_secs` for optional uploader `channel_id`.
    pub fn evaluate(
        &mut self,
        position_secs: f64,
        channel_id: Option<&ChannelId>,
    ) -> SponsorDecision {
        if !position_secs.is_finite() || self.is_channel_excluded(channel_id) {
            return SponsorDecision::None;
        }

        let active_idx = self.segments.iter().position(|seg| {
            seg.category != SponsorCategory::PoiHighlight
                && position_secs >= seg.start_secs
                && position_secs < seg.end_secs
        });
        let Some(idx) = active_idx else {
            return SponsorDecision::None;
        };

        let segment = self.segments[idx].clone();
        let action = self.action_for(segment.category);

        match action {
            SponsorAction::Ignore => SponsorDecision::None,
            SponsorAction::ShowInSeekBar => SponsorDecision::OverlayOnly { segment },
            SponsorAction::MuteAudio => {
                if self.unskipped_uuids.contains(&segment.uuid) {
                    SponsorDecision::OverlayOnly { segment }
                } else {
                    SponsorDecision::MuteAudio { segment }
                }
            }
            SponsorAction::PromptToSkip => {
                if self.unskipped_uuids.contains(&segment.uuid)
                    || self.skipped_uuids.contains(&segment.uuid)
                {
                    SponsorDecision::OverlayOnly { segment }
                } else {
                    SponsorDecision::PromptToSkip {
                        target_secs: segment.end_secs,
                        segment,
                    }
                }
            }
            SponsorAction::AutoSkip => {
                if self.unskipped_uuids.contains(&segment.uuid) {
                    return SponsorDecision::OverlayOnly { segment };
                }
                let target_secs = self.coalesced_auto_skip_end(idx);
                self.mark_range_skipped(segment.start_secs, target_secs);
                self.last_skip = Some(SkippedSegmentRecord {
                    uuid: segment.uuid.clone(),
                    category: segment.category,
                    previous_position_secs: position_secs,
                    skipped_to_secs: target_secs,
                });
                SponsorDecision::AutoSkip {
                    segment,
                    target_secs,
                }
            }
        }
    }

    /// Accepts a displayed skip prompt for `uuid`, recording it as skipped and returning the
    /// target seek timestamp.
    pub fn accept_prompt(&mut self, uuid: &str, current_position_secs: f64) -> Option<f64> {
        let seg = self.segments.iter().find(|s| s.uuid == uuid)?.clone();
        self.skipped_uuids.insert(seg.uuid.clone());
        self.unskipped_uuids.remove(&seg.uuid);
        self.last_skip = Some(SkippedSegmentRecord {
            uuid: seg.uuid,
            category: seg.category,
            previous_position_secs: current_position_secs,
            skipped_to_secs: seg.end_secs,
        });
        Some(seg.end_secs)
    }

    /// Undoes the most recent skip, marking the segment as unskipped so playback can pass through
    /// it without re-triggering an automatic jump, and returns the timestamp to seek back to.
    pub fn unskip_last(&mut self) -> Option<f64> {
        let record = self.last_skip.take()?;
        self.unskipped_uuids.insert(record.uuid);
        Some(record.previous_position_secs)
    }

    /// Re-skips a previously unskipped segment by `uuid` and returns its `end_secs` seek target.
    pub fn reskip(&mut self, uuid: &str, current_position_secs: f64) -> Option<f64> {
        let seg = self.segments.iter().find(|s| s.uuid == uuid)?.clone();
        self.unskipped_uuids.remove(uuid);
        self.skipped_uuids.insert(seg.uuid.clone());
        self.last_skip = Some(SkippedSegmentRecord {
            uuid: seg.uuid,
            category: seg.category,
            previous_position_secs: current_position_secs,
            skipped_to_secs: seg.end_secs,
        });
        Some(seg.end_secs)
    }

    fn action_for(&self, category: SponsorCategory) -> SponsorAction {
        self.actions
            .get(&category)
            .copied()
            .unwrap_or(SponsorAction::ShowInSeekBar)
    }

    fn coalesced_auto_skip_end(&self, start_idx: usize) -> f64 {
        let mut end = self.segments[start_idx].end_secs;
        for next in &self.segments[start_idx + 1..] {
            if self.action_for(next.category) != SponsorAction::AutoSkip {
                continue;
            }
            if self.unskipped_uuids.contains(&next.uuid) {
                continue;
            }
            if next.start_secs <= end + COALESCE_GAP_SECS && next.end_secs > end {
                end = next.end_secs;
            }
        }
        end
    }

    fn mark_range_skipped(&mut self, start: f64, end: f64) {
        for seg in &self.segments {
            if seg.start_secs >= start
                && seg.end_secs <= end
                && self.action_for(seg.category) == SponsorAction::AutoSkip
            {
                self.skipped_uuids.insert(seg.uuid.clone());
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct WireVideoEntry {
    #[serde(rename = "videoID")]
    video_id: String,
    #[serde(default)]
    segments: Vec<WireSegment>,
}

#[derive(Debug, Deserialize)]
struct WireSegment {
    #[serde(rename = "UUID", default)]
    uuid: String,
    category: String,
    segment: [f64; 2],
    #[serde(default)]
    votes: i32,
    #[serde(default)]
    description: String,
}

/// Parses a SponsorBlock hash-prefix JSON payload and filters segments matching `video_id`.
///
/// # Errors
/// Returns [`EnrichError::Parse`] if the JSON structure is malformed.
pub fn parse_prefix_response(
    json: &str,
    video_id: &VideoId,
    requested_categories: &[SponsorCategory],
) -> Result<SponsorVideoData, EnrichError> {
    let entries: Vec<WireVideoEntry> = serde_json::from_str(json)?;
    let filter_set: HashSet<SponsorCategory> = if requested_categories.is_empty() {
        SponsorCategory::ALL.into_iter().collect()
    } else {
        requested_categories.iter().copied().collect()
    };

    let mut data = SponsorVideoData::default();
    for entry in entries {
        if entry.video_id != video_id.as_str() {
            continue;
        }
        for seg in entry.segments {
            let start = seg.segment[0];
            let end = seg.segment[1];
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end < start {
                continue;
            }
            if seg.category == "chapter" {
                let title = seg.description.trim();
                if !title.is_empty() {
                    data.chapters.push(SponsorChapterSegment {
                        uuid: seg.uuid,
                        title: title.to_owned(),
                        start_secs: start,
                        end_secs: end,
                        votes: seg.votes,
                    });
                }
                continue;
            }
            if let Some(category) = parse_wire_category(&seg.category)
                && filter_set.contains(&category)
            {
                data.segments.push(SponsorSegment {
                    uuid: seg.uuid,
                    category,
                    start_secs: start,
                    end_secs: end,
                    votes: seg.votes,
                });
            }
        }
    }

    data.segments
        .sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    data.chapters
        .sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    Ok(data)
}

fn parse_wire_category(raw: &str) -> Option<SponsorCategory> {
    match raw {
        "sponsor" => Some(SponsorCategory::Sponsor),
        "selfpromo" => Some(SponsorCategory::Selfpromo),
        "interaction" => Some(SponsorCategory::Interaction),
        "intro" => Some(SponsorCategory::Intro),
        "outro" => Some(SponsorCategory::Outro),
        "preview" => Some(SponsorCategory::Preview),
        "music_offtopic" => Some(SponsorCategory::MusicOfftopic),
        "filler" => Some(SponsorCategory::Filler),
        "poi_highlight" => Some(SponsorCategory::PoiHighlight),
        _ => None,
    }
}

fn build_category_filter(categories: &[SponsorCategory]) -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = if categories.is_empty() {
        SponsorCategory::ALL.iter().map(|c| c.api_key()).collect()
    } else {
        categories.iter().map(|c| c.api_key()).collect()
    };
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
