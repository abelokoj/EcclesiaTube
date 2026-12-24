//! Multi-tab desktop shell workspace state, route history, tab groups, and profile scoping.

use serde::{Deserialize, Serialize};

use crate::error::ValidationError;
use crate::id::{ChannelId, PlaylistId, ProfileId, TabId, VideoId};
use crate::library::SearchFilters;
use crate::media::FeedKind;

/// Maximum entries retained per tab's back/forward navigation stack.
pub const MAX_ROUTE_HISTORY_ENTRIES: usize = 64;

/// Maximum closed tabs retained for reopen-closed-tab recovery.
pub const MAX_CLOSED_TABS_HISTORY: usize = 32;

/// Content tab available on a channel page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChannelTab {
    /// Channel home shelves.
    Home,
    /// Standard videos tab.
    #[default]
    Videos,
    /// Shorts tab.
    Shorts,
    /// Live streams tab.
    Live,
    /// Music/artist releases tab.
    Releases,
    /// Episodic shows tab.
    Shows,
    /// Podcasts tab.
    Podcasts,
    /// Courses tab.
    Courses,
    /// Channel playlists tab.
    Playlists,
    /// Community posts tab.
    Posts,
    /// Channel About metadata tab.
    About,
    /// In-channel search tab.
    Search,
}

/// Discovery feed category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscoveryCategory {
    /// General trending videos.
    #[default]
    Trending,
    /// Gaming trending feed.
    Gaming,
    /// Sports trending feed.
    Sports,
    /// Podcasts trending feed.
    Podcasts,
    /// Popular videos feed.
    Popular,
}

/// Every navigable view route inside an Ecclesia Tube tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "route", rename_all = "kebab-case")]
pub enum AppRoute {
    /// Active profile's subscriptions feed.
    Subscriptions {
        /// Selected feed bucket (`Videos`, `Shorts`, `Live`, `Posts`).
        tab: FeedKind,
    },
    /// Directory of subscribed channels and nested folders.
    SubscribedChannels,
    /// Dedicated channel page.
    Channel {
        /// Target channel identifier.
        channel_id: ChannelId,
        /// Selected channel tab.
        tab: ChannelTab,
    },
    /// Video Watch stage.
    Watch {
        /// Target video identifier.
        video_id: VideoId,
        /// Optional playlist context.
        playlist_id: Option<PlaylistId>,
        /// Optional initial start offset in seconds.
        start_secs: Option<u64>,
    },
    /// Local or remote playlist detail page.
    Playlist {
        /// Target playlist identifier.
        playlist_id: PlaylistId,
    },
    /// Local playlists index.
    UserPlaylists,
    /// Ephemeral Watch Queue view.
    WatchQueue,
    /// Local watch history view.
    History,
    /// Global filtered search results.
    Search {
        /// Executed query string.
        query: String,
        /// Applied search filters.
        filters: SearchFilters,
    },
    /// Regional discovery / trending page.
    Discovery {
        /// Discovery category.
        category: DiscoveryCategory,
    },
    /// Offline downloads and library view.
    Downloads,
    /// Settings screen with optional focused section slug.
    Settings {
        /// Optional section slug (for example `"appearance"` or `"parental"`).
        section: Option<String>,
    },
    /// Workspace profiles & folder manager.
    Profiles,
    /// Hashtag feed page.
    Hashtag {
        /// Hashtag string without leading `#`.
        tag: String,
    },
    /// Single community post detail view.
    Post {
        /// Post identifier.
        post_id: String,
    },
    /// Application About and diagnostics view.
    About,
}

impl Default for AppRoute {
    fn default() -> Self {
        Self::Subscriptions {
            tab: FeedKind::Videos,
        }
    }
}

/// Pin state for a desktop shell tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabPinState {
    /// Standard closeable tab.
    #[default]
    Unpinned,
    /// Compact pinned tab anchored to the left of the tab strip.
    Pinned,
}

/// Audio activity indicator and per-tab mute override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabAudioState {
    /// No active audio output.
    #[default]
    Silent,
    /// Actively playing audio.
    Playing,
    /// Audio muted at the tab level.
    Muted,
}

/// Memory hibernation state for inactive background tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabSleepState {
    /// Tab view state is live.
    #[default]
    Active,
    /// Tab metadata and route history are preserved while heavy views are released.
    Hibernated,
}

/// Whether opening a new tab activates it immediately or keeps focus on the current tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabActivation {
    /// Switch active focus to the newly opened tab.
    Activate,
    /// Keep focus on the existing active tab (middle-click behavior).
    Background,
}

/// Policy when closing a tab that may be pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloseTabMode {
    /// Refuse closing pinned tabs unless explicitly unpinned first.
    RespectPinned,
    /// Close the tab even if pinned.
    Force,
}

/// Visual tab group organizing related tabs in the title bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabGroup {
    /// Stable group identifier.
    pub id: String,
    /// Human-readable group title.
    pub title: String,
    /// Accent color (`#RRGGBB`).
    pub color_hex: String,
    /// Whether tabs in this group are visually collapsed.
    pub collapsed: bool,
}

/// Bounded per-tab back/forward navigation stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteHistory {
    entries: Vec<AppRoute>,
    cursor: usize,
}

impl RouteHistory {
    /// Creates a route history initialized with `initial_route`.
    #[must_use]
    pub fn new(initial_route: AppRoute) -> Self {
        Self {
            entries: vec![initial_route],
            cursor: 0,
        }
    }

    /// Returns the currently active route.
    #[must_use]
    pub fn current(&self) -> &AppRoute {
        // Invariant: `entries` always contains at least one element and `cursor < entries.len()`.
        &self.entries[self.cursor]
    }

    /// Returns `true` when navigating backward is possible.
    #[must_use]
    pub const fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    /// Returns `true` when navigating forward is possible.
    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Pushes `route`, truncating any forward branch and enforcing [`MAX_ROUTE_HISTORY_ENTRIES`].
    pub fn push(&mut self, route: AppRoute) {
        if self.entries.get(self.cursor) == Some(&route) {
            return;
        }
        self.entries.truncate(self.cursor + 1);
        self.entries.push(route);
        if self.entries.len() > MAX_ROUTE_HISTORY_ENTRIES {
            let overflow = self.entries.len() - MAX_ROUTE_HISTORY_ENTRIES;
            self.entries.drain(0..overflow);
        }
        self.cursor = self.entries.len().saturating_sub(1);
    }

    /// Steps backward one entry if possible and returns the newly active route.
    pub fn go_back(&mut self) -> Option<&AppRoute> {
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        self.entries.get(self.cursor)
    }

    /// Steps forward one entry if possible and returns the newly active route.
    pub fn go_forward(&mut self) -> Option<&AppRoute> {
        if self.cursor + 1 >= self.entries.len() {
            return None;
        }
        self.cursor += 1;
        self.entries.get(self.cursor)
    }

    /// Returns back history entries ordered from most recent to oldest.
    #[must_use]
    pub fn back_entries(&self) -> Vec<&AppRoute> {
        self.entries[..self.cursor].iter().rev().collect()
    }

    /// Returns forward history entries ordered from nearest to farthest.
    #[must_use]
    pub fn forward_entries(&self) -> Vec<&AppRoute> {
        if self.cursor + 1 >= self.entries.len() {
            Vec::new()
        } else {
            self.entries[self.cursor + 1..].iter().collect()
        }
    }
}

/// Complete state for a single desktop tab inside [`WorkspaceState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    /// Stable tab identifier.
    pub id: TabId,
    /// Display label rendered in the tab strip.
    pub title: String,
    /// Workspace profile owning this tab's feeds and channel context.
    pub profile_id: ProfileId,
    /// Back/forward navigation stack.
    pub history: RouteHistory,
    /// Pin state.
    pub pin_state: TabPinState,
    /// Audio activity / mute state.
    pub audio_state: TabAudioState,
    /// Active or hibernated memory state.
    pub sleep_state: TabSleepState,
    /// Optional tab group membership.
    pub group_id: Option<String>,
    /// Preserved vertical scroll position in logical pixels.
    pub scroll_offset_y: f32,
    /// Last activation timestamp in Unix epoch seconds.
    pub last_accessed_unix: i64,
}

/// Complete multi-tab desktop window workspace state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceState {
    active_profile_id: ProfileId,
    tabs: Vec<TabState>,
    active_tab_id: Option<TabId>,
    groups: Vec<TabGroup>,
    closed_tabs: Vec<TabState>,
    mini_player_video_id: Option<VideoId>,
    pip_video_id: Option<VideoId>,
    next_tab_seq: u64,
    next_group_seq: u64,
}

impl WorkspaceState {
    /// Initializes a workspace with one active tab scoped to `initial_profile`.
    #[must_use]
    pub fn new(
        initial_profile: ProfileId,
        initial_route: AppRoute,
        initial_title: impl Into<String>,
        now_unix: i64,
    ) -> Self {
        let mut ws = Self {
            active_profile_id: initial_profile,
            tabs: Vec::new(),
            active_tab_id: None,
            groups: Vec::new(),
            closed_tabs: Vec::new(),
            mini_player_video_id: None,
            pip_video_id: None,
            next_tab_seq: 0,
            next_group_seq: 0,
        };
        let _ = ws.open_tab(
            initial_route,
            initial_title,
            TabActivation::Activate,
            now_unix,
        );
        ws
    }

    /// Currently selected workspace profile.
    #[must_use]
    pub fn active_profile_id(&self) -> &ProfileId {
        &self.active_profile_id
    }

    /// Switches the active profile used for new tabs and workspace filtering.
    pub fn switch_profile(&mut self, profile_id: ProfileId) {
        self.active_profile_id = profile_id;
    }

    /// All open tabs in tab-bar order (pinned tabs always precede unpinned tabs).
    #[must_use]
    pub fn tabs(&self) -> &[TabState] {
        &self.tabs
    }

    /// Returns all open tabs belonging to `profile_id`.
    #[must_use]
    pub fn tabs_for_profile(&self, profile_id: &ProfileId) -> Vec<&TabState> {
        self.tabs
            .iter()
            .filter(|tab| &tab.profile_id == profile_id)
            .collect()
    }

    /// Active tab identifier, if any tab is open.
    #[must_use]
    pub fn active_tab_id(&self) -> Option<&TabId> {
        self.active_tab_id.as_ref()
    }

    /// Immutable reference to the currently active tab.
    #[must_use]
    pub fn active_tab(&self) -> Option<&TabState> {
        let id = self.active_tab_id.as_ref()?;
        self.tabs.iter().find(|t| &t.id == id)
    }

    /// Mutable reference to the currently active tab.
    pub fn active_tab_mut(&mut self) -> Option<&mut TabState> {
        let id = self.active_tab_id.clone()?;
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// All configured tab groups.
    #[must_use]
    pub fn groups(&self) -> &[TabGroup] {
        &self.groups
    }

    /// Active video ID docked inside the persistent shell mini-player, if any.
    #[must_use]
    pub fn mini_player_video(&self) -> Option<&VideoId> {
        self.mini_player_video_id.as_ref()
    }

    /// Sets or clears the persistent shell mini-player video.
    pub fn set_mini_player_video(&mut self, video_id: Option<VideoId>) {
        self.mini_player_video_id = video_id;
    }

    /// Active video ID detached into the floating picture-in-picture window, if any.
    #[must_use]
    pub fn pip_video(&self) -> Option<&VideoId> {
        self.pip_video_id.as_ref()
    }

    /// Sets or clears the floating picture-in-picture video.
    pub fn set_pip_video(&mut self, video_id: Option<VideoId>) {
        self.pip_video_id = video_id;
    }

    /// Opens a new tab scoped to the active profile and returns its [`TabId`].
    pub fn open_tab(
        &mut self,
        route: AppRoute,
        title: impl Into<String>,
        activation: TabActivation,
        now_unix: i64,
    ) -> TabId {
        let id = self.allocate_tab_id();
        let tab = TabState {
            id: id.clone(),
            title: title.into(),
            profile_id: self.active_profile_id.clone(),
            history: RouteHistory::new(route),
            pin_state: TabPinState::Unpinned,
            audio_state: TabAudioState::Silent,
            sleep_state: TabSleepState::Active,
            group_id: None,
            scroll_offset_y: 0.0,
            last_accessed_unix: now_unix,
        };
        self.tabs.push(tab);
        if matches!(activation, TabActivation::Activate) || self.active_tab_id.is_none() {
            self.active_tab_id = Some(id.clone());
        }
        id
    }

    /// Closes `tab_id` under `mode`, pushing it onto the reopen stack and picking an adjacent active tab.
    pub fn close_tab(&mut self, tab_id: &TabId, mode: CloseTabMode) -> Option<TabState> {
        let idx = self.tabs.iter().position(|t| &t.id == tab_id)?;
        if matches!(mode, CloseTabMode::RespectPinned)
            && matches!(self.tabs[idx].pin_state, TabPinState::Pinned)
        {
            return None;
        }
        let removed = self.tabs.remove(idx);
        if self.active_tab_id.as_ref() == Some(tab_id) {
            if self.tabs.is_empty() {
                self.active_tab_id = None;
            } else {
                let next_idx = idx.min(self.tabs.len().saturating_sub(1));
                self.active_tab_id = Some(self.tabs[next_idx].id.clone());
            }
        }
        self.closed_tabs.push(removed.clone());
        if self.closed_tabs.len() > MAX_CLOSED_TABS_HISTORY {
            let overflow = self.closed_tabs.len() - MAX_CLOSED_TABS_HISTORY;
            self.closed_tabs.drain(0..overflow);
        }
        Some(removed)
    }

    /// Reopens the most recently closed tab and activates it.
    pub fn reopen_last_closed_tab(&mut self, now_unix: i64) -> Option<TabId> {
        let mut tab = self.closed_tabs.pop()?;
        tab.sleep_state = TabSleepState::Active;
        tab.last_accessed_unix = now_unix;
        let id = tab.id.clone();
        if matches!(tab.pin_state, TabPinState::Pinned) {
            let insert_at = self.pinned_count();
            self.tabs.insert(insert_at, tab);
        } else {
            self.tabs.push(tab);
        }
        self.active_tab_id = Some(id.clone());
        Some(id)
    }

    /// Activates `tab_id` and wakes it if hibernated. Returns `true` if found.
    pub fn activate_tab(&mut self, tab_id: &TabId, now_unix: i64) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| &t.id == tab_id) else {
            return false;
        };
        tab.sleep_state = TabSleepState::Active;
        tab.last_accessed_unix = now_unix;
        self.active_tab_id = Some(tab_id.clone());
        true
    }

    /// Cycles activation forward to the next tab (wrapping around).
    pub fn activate_next_tab(&mut self, now_unix: i64) -> Option<TabId> {
        if self.tabs.is_empty() {
            return None;
        }
        let next_idx = match self.active_tab_index() {
            Some(idx) => (idx + 1) % self.tabs.len(),
            None => 0,
        };
        let id = self.tabs[next_idx].id.clone();
        self.activate_tab(&id, now_unix);
        Some(id)
    }

    /// Cycles activation backward to the previous tab (wrapping around).
    pub fn activate_prev_tab(&mut self, now_unix: i64) -> Option<TabId> {
        if self.tabs.is_empty() {
            return None;
        }
        let prev_idx = match self.active_tab_index() {
            Some(idx) => (idx + self.tabs.len() - 1) % self.tabs.len(),
            None => 0,
        };
        let id = self.tabs[prev_idx].id.clone();
        self.activate_tab(&id, now_unix);
        Some(id)
    }

    /// Navigates the active tab to `route` and updates its title.
    pub fn navigate_active(&mut self, route: AppRoute, title: impl Into<String>) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        tab.history.push(route);
        tab.title = title.into();
        tab.scroll_offset_y = 0.0;
        true
    }

    /// Navigates backward inside the active tab's history.
    pub fn go_back_active(&mut self) -> Option<&AppRoute> {
        self.active_tab_mut()?.history.go_back()
    }

    /// Navigates forward inside the active tab's history.
    pub fn go_forward_active(&mut self) -> Option<&AppRoute> {
        self.active_tab_mut()?.history.go_forward()
    }

    /// Updates a tab's pin state and repositions it to preserve the pinned-first invariant.
    pub fn set_tab_pinned(&mut self, tab_id: &TabId, pin_state: TabPinState) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| &t.id == tab_id) else {
            return false;
        };
        if self.tabs[idx].pin_state == pin_state {
            return true;
        }
        let mut tab = self.tabs.remove(idx);
        tab.pin_state = pin_state;
        let insert_at = self.pinned_count();
        self.tabs.insert(insert_at, tab);
        true
    }

    /// Updates a tab's audio activity or mute state.
    pub fn set_tab_audio_state(&mut self, tab_id: &TabId, audio_state: TabAudioState) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| &t.id == tab_id) else {
            return false;
        };
        tab.audio_state = audio_state;
        true
    }

    /// Reorders a tab within its pinned or unpinned partition.
    ///
    /// # Errors
    /// Returns [`ValidationError::OutOfRange`] when either index is invalid or crosses the
    /// pinned/unpinned boundary.
    pub fn reorder_tab(
        &mut self,
        from_index: usize,
        to_index: usize,
    ) -> Result<(), ValidationError> {
        let len = self.tabs.len();
        if from_index >= len {
            return Err(ValidationError::OutOfRange {
                field: "from_index",
                value: i64::try_from(from_index).unwrap_or(i64::MAX),
                min: 0,
                max: i64::try_from(len.saturating_sub(1)).unwrap_or(i64::MAX),
            });
        }
        let pinned_count = self.pinned_count();
        let is_pinned = matches!(self.tabs[from_index].pin_state, TabPinState::Pinned);
        let (min_idx, max_idx) = if is_pinned {
            (0, pinned_count.saturating_sub(1))
        } else {
            (pinned_count, len.saturating_sub(1))
        };
        if !(min_idx..=max_idx).contains(&to_index) {
            return Err(ValidationError::OutOfRange {
                field: "to_index",
                value: i64::try_from(to_index).unwrap_or(i64::MAX),
                min: i64::try_from(min_idx).unwrap_or(i64::MAX),
                max: i64::try_from(max_idx).unwrap_or(i64::MAX),
            });
        }
        let tab = self.tabs.remove(from_index);
        self.tabs.insert(to_index, tab);
        Ok(())
    }

    /// Creates a new tab group and returns its identifier.
    pub fn create_group(
        &mut self,
        title: impl Into<String>,
        color_hex: impl Into<String>,
    ) -> String {
        self.next_group_seq = self.next_group_seq.saturating_add(1);
        let id = format!("grp-{}", self.next_group_seq);
        self.groups.push(TabGroup {
            id: id.clone(),
            title: title.into(),
            color_hex: color_hex.into(),
            collapsed: false,
        });
        id
    }

    /// Assigns `tab_id` to `group_id` (or removes group membership when `None`).
    pub fn assign_tab_to_group(&mut self, tab_id: &TabId, group_id: Option<String>) -> bool {
        if let Some(ref gid) = group_id
            && !self.groups.iter().any(|g| g.id == *gid)
        {
            return false;
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| &t.id == tab_id) else {
            return false;
        };
        tab.group_id = group_id;
        true
    }

    /// Toggles collapsed state of a tab group. Returns `true` if the group exists.
    pub fn toggle_group_collapsed(&mut self, group_id: &str) -> bool {
        let Some(group) = self.groups.iter_mut().find(|g| g.id == group_id) else {
            return false;
        };
        group.collapsed = !group.collapsed;
        true
    }

    /// Hibernates inactive silent tabs whose `last_accessed_unix < idle_before_unix`.
    pub fn hibernate_inactive_tabs(&mut self, idle_before_unix: i64) -> usize {
        let active_id = self.active_tab_id.clone();
        let mut count = 0;
        for tab in &mut self.tabs {
            if active_id.as_ref() == Some(&tab.id) {
                continue;
            }
            if matches!(tab.audio_state, TabAudioState::Playing) {
                continue;
            }
            if matches!(tab.sleep_state, TabSleepState::Active)
                && tab.last_accessed_unix < idle_before_unix
            {
                tab.sleep_state = TabSleepState::Hibernated;
                count += 1;
            }
        }
        count
    }

    fn pinned_count(&self) -> usize {
        self.tabs
            .iter()
            .filter(|t| matches!(t.pin_state, TabPinState::Pinned))
            .count()
    }

    fn active_tab_index(&self) -> Option<usize> {
        let active = self.active_tab_id.as_ref()?;
        self.tabs.iter().position(|t| &t.id == active)
    }

    fn allocate_tab_id(&mut self) -> TabId {
        self.next_tab_seq = self.next_tab_seq.saturating_add(1);
        TabId::from_internal(format!("tab-{}", self.next_tab_seq))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_history_back_forward_and_branch_truncation() {
        let mut hist = RouteHistory::new(AppRoute::default());
        assert!(!hist.can_go_back());
        assert!(!hist.can_go_forward());

        hist.push(AppRoute::History);
        hist.push(AppRoute::Downloads);
        assert!(hist.can_go_back());
        assert_eq!(hist.go_back(), Some(&AppRoute::History));
        assert!(hist.can_go_forward());

        // Pushing a new route after going back truncates forward branch.
        hist.push(AppRoute::About);
        assert!(!hist.can_go_forward());
        assert_eq!(hist.current(), &AppRoute::About);
    }

    #[test]
    fn workspace_pinning_groups_hibernation_and_reopen_closed() {
        let profile = ProfileId::try_new("all-channels").expect("profile");
        let mut ws = WorkspaceState::new(profile, AppRoute::default(), "Subscriptions", 100);
        let t1 = ws.active_tab_id().expect("t1").clone();
        let t2 = ws.open_tab(AppRoute::History, "History", TabActivation::Background, 101);
        let t3 = ws.open_tab(
            AppRoute::Downloads,
            "Downloads",
            TabActivation::Activate,
            200,
        );

        // Pin t3; it must move to slot 0 ahead of unpinned tabs.
        assert!(ws.set_tab_pinned(&t3, TabPinState::Pinned));
        assert_eq!(ws.tabs()[0].id, t3);

        // Pinned tab resists RespectPinned close.
        assert!(ws.close_tab(&t3, CloseTabMode::RespectPinned).is_none());

        // Close t2 and reopen it.
        assert!(ws.close_tab(&t2, CloseTabMode::RespectPinned).is_some());
        assert_eq!(ws.tabs().len(), 2);
        let reopened = ws.reopen_last_closed_tab(210).expect("reopen");
        assert_eq!(reopened, t2);
        assert_eq!(ws.tabs().len(), 3);

        // Tab group assignment and collapse toggle.
        let grp = ws.create_group("Research", "#3B82F6");
        assert!(ws.assign_tab_to_group(&t1, Some(grp.clone())));
        assert!(ws.toggle_group_collapsed(&grp));
        assert!(ws.groups()[0].collapsed);

        // Hibernation skips active tab (t2) and audio-playing tab (t3), sleeps idle t1.
        ws.set_tab_audio_state(&t3, TabAudioState::Playing);
        let slept = ws.hibernate_inactive_tabs(150);
        assert_eq!(slept, 1);
        let t1_state = ws.tabs().iter().find(|t| t.id == t1).expect("t1");
        assert_eq!(t1_state.sleep_state, TabSleepState::Hibernated);
        // Activating wakes it immediately.
        assert!(ws.activate_tab(&t1, 300));
        let t1_awake = ws.tabs().iter().find(|t| t.id == t1).expect("t1");
        assert_eq!(t1_awake.sleep_state, TabSleepState::Active);
    }
}
