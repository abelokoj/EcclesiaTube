//! Distraction-free UI visibility evaluator and content filtering engine.

use std::collections::BTreeSet;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::id::ChannelId;
use crate::media::{FeedKind, VideoSummary};
use crate::settings::DistractionSettings;

/// UI surface where content filtering rules are evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterSurface {
    /// Subscription feeds (`Videos`, `Shorts`, `Live`, `Posts`).
    SubscriptionsFeed,
    /// Individual channel page tabs.
    ChannelPage,
    /// Watch page related recommendations.
    Recommendations,
    /// Global search results.
    SearchResults,
    /// Saved or remote playlist view.
    PlaylistView,
}

/// Optional per-channel overrides taking precedence over global feed/player defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelFilterOverride {
    /// Target channel identifier.
    pub channel_id: ChannelId,
    /// Optional per-channel default playback speed (`0.25..=10.0`).
    pub playback_rate: Option<f32>,
    /// Exclude this channel from SponsorBlock automatic skipping.
    pub exclude_sponsorblock: bool,
    /// Explicit override for hiding Shorts from this channel (`None` = inherit global).
    pub hide_shorts: Option<bool>,
    /// Explicit override for hiding live streams from this channel (`None` = inherit global).
    pub hide_live: Option<bool>,
    /// Bypass global title keyword and regex filters for this channel.
    pub bypass_title_filters: bool,
    /// Bypass global min/max duration filters for this channel.
    pub bypass_duration_filters: bool,
}

impl ChannelFilterOverride {
    /// Creates a neutral override inheriting every global setting for `channel_id`.
    #[must_use]
    pub fn inherit_all(channel_id: ChannelId) -> Self {
        Self {
            channel_id,
            playback_rate: None,
            exclude_sponsorblock: false,
            hide_shorts: None,
            hide_live: None,
            bypass_title_filters: false,
            bypass_duration_filters: false,
        }
    }
}

/// Runtime context supplied alongside a [`VideoSummary`] during content filtering.
#[derive(Debug, Clone, Copy)]
pub struct VideoFilterContext<'a> {
    /// Surface requesting visibility evaluation.
    pub surface: FilterSurface,
    /// Whether the video is already marked watched in local history.
    pub is_watched: bool,
    /// Whether the uploader channel is in the active profile's subscriptions.
    pub is_subscribed: bool,
    /// Whether the video is gated behind channel membership.
    pub is_members_only: bool,
    /// Whether the video carries an AI-generated content disclosure.
    pub is_ai_generated: bool,
    /// Optional per-channel override record.
    pub channel_override: Option<&'a ChannelFilterOverride>,
}

impl VideoFilterContext<'_> {
    /// Creates a default context for `surface`.
    #[must_use]
    pub const fn for_surface(surface: FilterSurface) -> Self {
        Self {
            surface,
            is_watched: false,
            is_subscribed: true,
            is_members_only: false,
            is_ai_generated: false,
            channel_override: None,
        }
    }
}

/// Explanation for why a video item was hidden by [`ContentFilterEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterReason {
    /// Uploader channel is listed in `hidden_channels`.
    BlockedChannel,
    /// Video ID was explicitly dismissed by the user.
    DismissedVideo,
    /// Title matched a forbidden case-insensitive keyword.
    ForbiddenTitleKeyword(String),
    /// Title matched a forbidden regular expression.
    ForbiddenTitleRegex(String),
    /// Duration fell below the configured minimum.
    DurationBelowMinimum {
        /// Video duration in seconds.
        duration_secs: u64,
        /// Configured minimum threshold in seconds.
        min_secs: u64,
    },
    /// Duration exceeded the configured maximum.
    DurationAboveMaximum {
        /// Video duration in seconds.
        duration_secs: u64,
        /// Configured maximum threshold in seconds.
        max_secs: u64,
    },
    /// Shorts are hidden globally or by per-channel override.
    ShortsHidden,
    /// Live broadcasts are hidden globally or by per-channel override.
    LiveStreamHidden,
    /// Scheduled upcoming premieres are hidden.
    UpcomingPremiereHidden,
    /// Video is already watched and hide-watched is active on feeds.
    AlreadyWatched,
    /// Video is from an unsubscribed channel on recommendations.
    UnsubscribedChannel,
    /// Members-only paywalled items are hidden.
    MembersOnlyHidden,
    /// Disclosed AI-generated items are hidden.
    AiGeneratedHidden,
}

/// Outcome of evaluating a [`VideoSummary`] against [`ContentFilterEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterDecision {
    /// Video should be shown.
    Allow,
    /// Video should be filtered out for the given reason.
    Hidden(FilterReason),
}

impl FilterDecision {
    /// Returns `true` when the item is allowed to render.
    #[must_use]
    pub const fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// All 36+ UI distraction-free toggles queryable by shell, feed, channel, and Watch views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DistractionElement {
    /// Video view counts.
    ViewCounts,
    /// Channel subscriber counts.
    SubscriberCounts,
    /// Video like and dislike counts.
    LikeCounts,
    /// Video and card share buttons.
    SharingActions,
    /// Comments panel on Watch page.
    Comments,
    /// Comment like counts.
    CommentLikes,
    /// Comment author avatars.
    CommentAvatars,
    /// Live chat panel on Watch page.
    LiveChat,
    /// Related recommendation cards on Watch page.
    Recommendations,
    /// Chapter list on Watch page.
    Chapters,
    /// Description box on Watch page.
    Description,
    /// Shorts shelves and Shorts badges globally.
    Shorts,
    /// Trending / Discovery entry in sidebar.
    DiscoveryInSidebar,
    /// Popular entry in sidebar.
    PopularInSidebar,
    /// Playlists section in sidebar.
    PlaylistsInSidebar,
    /// Active subscriptions channel quick-list in sidebar.
    ActiveSubscriptionsInSidebar,
    /// Subscriptions page Videos tab.
    SubscriptionsVideosTab,
    /// Subscriptions page Shorts tab.
    SubscriptionsShortsTab,
    /// Subscriptions page Live tab.
    SubscriptionsLiveTab,
    /// Subscriptions page Posts tab.
    SubscriptionsPostsTab,
    /// Channel page Home tab.
    ChannelHomeTab,
    /// Channel page Shorts tab.
    ChannelShortsTab,
    /// Channel page Playlists tab.
    ChannelPlaylistsTab,
    /// Channel page Podcasts tab.
    ChannelPodcastsTab,
    /// Channel page Shows tab.
    ChannelShowsTab,
    /// Channel page Posts tab.
    ChannelPostsTab,
    /// Channel page Releases tab.
    ChannelReleasesTab,
    /// Channel page Courses tab.
    ChannelCoursesTab,
    /// Channel page Featured Channels rail.
    FeaturedChannels,
    /// External platform link items in menus.
    ExternalPlatformLinks,
    /// Thumbnail blur veil until hovered.
    ThumbnailBlur,
}

/// Error returned when a user-supplied regex filter fails to compile.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid title filter regex `{pattern}`: {detail}")]
pub struct FilterCompileError {
    /// Raw regex pattern that failed compilation.
    pub pattern: String,
    /// Regex parser diagnostic.
    pub detail: String,
}

/// Pre-compiled distraction-free UI & content filtering engine.
#[derive(Debug, Clone)]
pub struct ContentFilterEngine {
    settings: DistractionSettings,
    blocked_channels: BTreeSet<String>,
    dismissed_videos: BTreeSet<String>,
    forbidden_keywords: Vec<String>,
    forbidden_regexes: Vec<(String, Regex)>,
}

impl ContentFilterEngine {
    /// Compiles [`DistractionSettings`] into a fast lookup engine.
    ///
    /// # Errors
    /// Returns [`FilterCompileError`] if any regex in `forbidden_title_regexes` is invalid.
    pub fn compile(settings: &DistractionSettings) -> Result<Self, FilterCompileError> {
        let blocked_channels: BTreeSet<String> = settings
            .hidden_channels
            .iter()
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty())
            .collect();

        let dismissed_videos: BTreeSet<String> = settings
            .dismissed_video_ids
            .iter()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .collect();

        let forbidden_keywords: Vec<String> = settings
            .forbidden_title_terms
            .iter()
            .map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| !k.is_empty())
            .collect();

        let mut forbidden_regexes = Vec::with_capacity(settings.forbidden_title_regexes.len());
        for raw in &settings.forbidden_title_regexes {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let re = RegexBuilder::new(trimmed)
                .case_insensitive(true)
                .build()
                .map_err(|err| FilterCompileError {
                    pattern: trimmed.to_owned(),
                    detail: err.to_string(),
                })?;
            forbidden_regexes.push((trimmed.to_owned(), re));
        }

        Ok(Self {
            settings: settings.clone(),
            blocked_channels,
            dismissed_videos,
            forbidden_keywords,
            forbidden_regexes,
        })
    }

    /// Evaluates whether `video` should be shown or hidden under `ctx`.
    #[must_use]
    pub fn evaluate(&self, video: &VideoSummary, ctx: &VideoFilterContext<'_>) -> FilterDecision {
        if !self.blocked_channels.is_empty() {
            let cid = video.channel_id.as_str();
            let is_blocked = if cid.bytes().any(|b| b.is_ascii_uppercase()) {
                self.blocked_channels.contains(&cid.to_ascii_lowercase())
            } else {
                self.blocked_channels.contains(cid)
            };
            if is_blocked {
                return FilterDecision::Hidden(FilterReason::BlockedChannel);
            }
        }

        if !self.dismissed_videos.is_empty() && self.dismissed_videos.contains(video.id.as_str()) {
            return FilterDecision::Hidden(FilterReason::DismissedVideo);
        }

        let hide_shorts = ctx
            .channel_override
            .and_then(|ov| ov.hide_shorts)
            .unwrap_or(self.settings.hide_shorts);
        if hide_shorts && matches!(video.kind, FeedKind::Shorts) {
            return FilterDecision::Hidden(FilterReason::ShortsHidden);
        }

        let hide_live = ctx
            .channel_override
            .and_then(|ov| ov.hide_live)
            .unwrap_or(self.settings.hide_live_streams);
        if hide_live && (video.is_live || matches!(video.kind, FeedKind::Live)) {
            return FilterDecision::Hidden(FilterReason::LiveStreamHidden);
        }

        if self.settings.hide_upcoming_premieres && video.is_upcoming {
            return FilterDecision::Hidden(FilterReason::UpcomingPremiereHidden);
        }

        if self.settings.hide_members_only && ctx.is_members_only {
            return FilterDecision::Hidden(FilterReason::MembersOnlyHidden);
        }

        if self.settings.hide_ai_generated_content && ctx.is_ai_generated {
            return FilterDecision::Hidden(FilterReason::AiGeneratedHidden);
        }

        if self.settings.hide_watched_in_feeds
            && matches!(ctx.surface, FilterSurface::SubscriptionsFeed)
            && ctx.is_watched
        {
            return FilterDecision::Hidden(FilterReason::AlreadyWatched);
        }

        if self.settings.hide_unsubscribed_recommendations
            && matches!(ctx.surface, FilterSurface::Recommendations)
            && !ctx.is_subscribed
        {
            return FilterDecision::Hidden(FilterReason::UnsubscribedChannel);
        }

        let bypass_duration = ctx
            .channel_override
            .is_some_and(|ov| ov.bypass_duration_filters);
        if !bypass_duration && let Some(dur) = video.duration_secs {
            if let Some(min_secs) = self.settings.min_duration_secs
                && dur < min_secs
            {
                return FilterDecision::Hidden(FilterReason::DurationBelowMinimum {
                    duration_secs: dur,
                    min_secs,
                });
            }
            if let Some(max_secs) = self.settings.max_duration_secs
                && dur > max_secs
            {
                return FilterDecision::Hidden(FilterReason::DurationAboveMaximum {
                    duration_secs: dur,
                    max_secs,
                });
            }
        }

        let bypass_title = ctx
            .channel_override
            .is_some_and(|ov| ov.bypass_title_filters);
        if !bypass_title {
            if !self.forbidden_keywords.is_empty() {
                let lower_title = video.title.to_ascii_lowercase();
                for kw in &self.forbidden_keywords {
                    if lower_title.contains(kw) {
                        return FilterDecision::Hidden(FilterReason::ForbiddenTitleKeyword(
                            kw.clone(),
                        ));
                    }
                }
            }
            for (pattern, re) in &self.forbidden_regexes {
                if re.is_match(&video.title) {
                    return FilterDecision::Hidden(FilterReason::ForbiddenTitleRegex(
                        pattern.clone(),
                    ));
                }
            }
        }

        FilterDecision::Allow
    }

    /// Filters a slice of videos using `ctx_fn` for per-item metadata.
    #[must_use]
    pub fn filter_videos<'a, F>(
        &self,
        videos: &'a [VideoSummary],
        ctx_fn: F,
    ) -> Vec<&'a VideoSummary>
    where
        F: Fn(&VideoSummary) -> VideoFilterContext<'a>,
    {
        videos
            .iter()
            .filter(|video| self.evaluate(video, &ctx_fn(video)).is_allowed())
            .collect()
    }

    /// Formats a video title according to `calm_titles` (calming ALL-CAPS shouting and excess `!!!`).
    #[must_use]
    pub fn format_display_title(&self, raw_title: &str) -> String {
        if !self.settings.calm_titles {
            return raw_title.to_owned();
        }
        calm_shouted_title(raw_title)
    }

    /// Returns `true` when the given UI distraction element should be hidden or veiled.
    #[must_use]
    pub const fn is_element_hidden(&self, element: DistractionElement) -> bool {
        match element {
            DistractionElement::ViewCounts => self.settings.hide_view_counts,
            DistractionElement::SubscriberCounts => self.settings.hide_subscriber_counts,
            DistractionElement::LikeCounts => self.settings.hide_like_counts,
            DistractionElement::SharingActions => self.settings.hide_sharing_actions,
            DistractionElement::Comments => self.settings.hide_comments,
            DistractionElement::CommentLikes => self.settings.hide_comment_likes,
            DistractionElement::CommentAvatars => self.settings.hide_comment_avatars,
            DistractionElement::LiveChat => self.settings.hide_live_chat,
            DistractionElement::Recommendations => self.settings.hide_recommendations,
            DistractionElement::Chapters => self.settings.hide_chapters,
            DistractionElement::Description => self.settings.hide_description,
            DistractionElement::Shorts => self.settings.hide_shorts,
            DistractionElement::DiscoveryInSidebar => self.settings.hide_discovery,
            DistractionElement::PopularInSidebar => self.settings.hide_popular_in_sidebar,
            DistractionElement::PlaylistsInSidebar => self.settings.hide_playlists_in_sidebar,
            DistractionElement::ActiveSubscriptionsInSidebar => {
                self.settings.hide_active_subscriptions_in_sidebar
            }
            DistractionElement::SubscriptionsVideosTab => {
                self.settings.hide_subscriptions_videos_tab
            }
            DistractionElement::SubscriptionsShortsTab => {
                self.settings.hide_subscriptions_shorts_tab || self.settings.hide_shorts
            }
            DistractionElement::SubscriptionsLiveTab => {
                self.settings.hide_subscriptions_live_tab || self.settings.hide_live_streams
            }
            DistractionElement::SubscriptionsPostsTab => self.settings.hide_subscriptions_posts_tab,
            DistractionElement::ChannelHomeTab => self.settings.hide_channel_home_tab,
            DistractionElement::ChannelShortsTab => {
                self.settings.hide_channel_shorts_tab || self.settings.hide_shorts
            }
            DistractionElement::ChannelPlaylistsTab => self.settings.hide_channel_playlists_tab,
            DistractionElement::ChannelPodcastsTab => self.settings.hide_channel_podcasts_tab,
            DistractionElement::ChannelShowsTab => self.settings.hide_channel_shows_tab,
            DistractionElement::ChannelPostsTab => self.settings.hide_channel_posts_tab,
            DistractionElement::ChannelReleasesTab => self.settings.hide_channel_releases_tab,
            DistractionElement::ChannelCoursesTab => self.settings.hide_channel_courses_tab,
            DistractionElement::FeaturedChannels => self.settings.hide_featured_channels,
            DistractionElement::ExternalPlatformLinks => self.settings.hide_external_platform_links,
            DistractionElement::ThumbnailBlur => self.settings.blur_thumbnails,
        }
    }
}

fn calm_shouted_title(raw: &str) -> String {
    let mut needs_work = false;
    let mut prev_punct: Option<char> = None;
    for ch in raw.chars() {
        if matches!(ch, '!' | '?') {
            if prev_punct == Some(ch) {
                needs_work = true;
                break;
            }
            prev_punct = Some(ch);
        } else {
            prev_punct = None;
        }
    }
    if !needs_work {
        for word in raw.split_whitespace() {
            if is_shouted_word(word) {
                needs_work = true;
                break;
            }
        }
    }
    if !needs_work {
        return raw.to_owned();
    }

    let mut out = String::with_capacity(raw.len());
    let mut prev_word_punct: Option<char> = None;
    for (idx, word) in raw.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
            prev_word_punct = None;
        }
        let calm_word = is_shouted_word(word);
        let mut first_in_first_word = idx == 0;
        for ch in word.chars() {
            if matches!(ch, '!' | '?') {
                if prev_word_punct == Some(ch) {
                    continue;
                }
                prev_word_punct = Some(ch);
                out.push(ch);
                first_in_first_word = false;
            } else {
                prev_word_punct = None;
                if calm_word {
                    if first_in_first_word {
                        for uc in ch.to_uppercase() {
                            out.push(uc);
                        }
                        first_in_first_word = false;
                    } else {
                        for lc in ch.to_lowercase() {
                            out.push(lc);
                        }
                    }
                } else {
                    out.push(ch);
                    first_in_first_word = false;
                }
            }
        }
    }
    out
}

fn is_shouted_word(word: &str) -> bool {
    let mut alpha_count = 0usize;
    for ch in word.chars() {
        if ch.is_alphabetic() {
            if !ch.is_uppercase() {
                return false;
            }
            alpha_count += 1;
        }
    }
    alpha_count >= 4
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::VideoId;

    fn make_video(id: &str, channel: &str, title: &str, duration: Option<u64>) -> VideoSummary {
        VideoSummary {
            id: VideoId::try_new(id).expect("id"),
            title: title.to_owned(),
            channel_id: ChannelId::try_new(channel).expect("channel"),
            channel_name: "Channel".to_owned(),
            duration_secs: duration,
            view_count: None,
            published_unix: None,
            thumbnail_url: None,
            kind: FeedKind::Videos,
            is_live: false,
            is_upcoming: false,
        }
    }

    #[test]
    fn filters_channels_keywords_regex_duration_and_flags() {
        let mut settings = DistractionSettings::default();
        settings.hidden_channels.push("UC_blocked".to_owned());
        settings.forbidden_title_terms.push("clickbait".to_owned());
        settings
            .forbidden_title_regexes
            .push(r"episode\s+#\d+".to_owned());
        settings.min_duration_secs = Some(60);
        settings.max_duration_secs = Some(3600);
        settings.hide_shorts = true;
        settings.hide_upcoming_premieres = true;
        settings.hide_watched_in_feeds = true;

        let engine = ContentFilterEngine::compile(&settings).expect("compile");
        let base_ctx = VideoFilterContext::for_surface(FilterSurface::SubscriptionsFeed);

        let blocked = make_video("v1", "UC_blocked", "Normal Title", Some(300));
        assert_eq!(
            engine.evaluate(&blocked, &base_ctx),
            FilterDecision::Hidden(FilterReason::BlockedChannel)
        );

        let kw = make_video("v2", "UC_ok", "Biggest CLICKBAIT ever", Some(300));
        assert!(matches!(
            engine.evaluate(&kw, &base_ctx),
            FilterDecision::Hidden(FilterReason::ForbiddenTitleKeyword(_))
        ));

        let re = make_video("v3", "UC_ok", "Podcast Episode #42", Some(300));
        assert!(matches!(
            engine.evaluate(&re, &base_ctx),
            FilterDecision::Hidden(FilterReason::ForbiddenTitleRegex(_))
        ));

        let too_short = make_video("v4", "UC_ok", "Tiny Clip", Some(25));
        assert!(matches!(
            engine.evaluate(&too_short, &base_ctx),
            FilterDecision::Hidden(FilterReason::DurationBelowMinimum { .. })
        ));

        let mut premiere = make_video("v5", "UC_ok", "Premiere Event", Some(600));
        premiere.is_upcoming = true;
        assert_eq!(
            engine.evaluate(&premiere, &base_ctx),
            FilterDecision::Hidden(FilterReason::UpcomingPremiereHidden)
        );

        // Per-channel override allows Shorts and bypasses title filters for a trusted channel.
        let mut short_video = make_video("v6", "UC_trusted", "Episode #99 Short", Some(30));
        short_video.kind = FeedKind::Shorts;
        let ov = ChannelFilterOverride {
            channel_id: ChannelId::try_new("UC_trusted").expect("id"),
            playback_rate: Some(1.5),
            exclude_sponsorblock: true,
            hide_shorts: Some(false),
            hide_live: None,
            bypass_title_filters: true,
            bypass_duration_filters: true,
        };
        let mut override_ctx = base_ctx;
        override_ctx.channel_override = Some(&ov);
        assert_eq!(
            engine.evaluate(&short_video, &override_ctx),
            FilterDecision::Allow
        );
    }

    #[test]
    fn calm_titles_normalizes_shouting_and_excess_punctuation() {
        let settings = DistractionSettings {
            calm_titles: true,
            ..DistractionSettings::default()
        };
        let engine = ContentFilterEngine::compile(&settings).expect("compile");
        assert_eq!(
            engine.format_display_title("THIS IS INSANE!!! CPU REVIEW???"),
            "This IS insane! CPU review?"
        );
    }

    #[test]
    fn invalid_regex_returns_compile_error() {
        let settings = DistractionSettings {
            forbidden_title_regexes: vec!["[unclosed".to_owned()],
            ..DistractionSettings::default()
        };
        assert!(ContentFilterEngine::compile(&settings).is_err());
    }
}
