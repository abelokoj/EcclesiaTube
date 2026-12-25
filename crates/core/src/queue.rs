//! Ephemeral Watch Queue model strictly distinct from saved local playlists.

use serde::{Deserialize, Serialize};

use crate::error::ValidationError;
use crate::id::PlaylistId;
use crate::media::{PlaylistEntry, PlaylistSummary, VideoSummary};

/// Repeat behavior when reaching the end of an active [`WatchQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QueueLoopMode {
    /// Stop playback after the final queued item.
    #[default]
    Off,
    /// Wrap around to the first item after the final item finishes.
    RepeatAll,
    /// Repeat the currently active item indefinitely.
    RepeatOne,
}

/// Ordering strategy for advancing through a [`WatchQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QueueShuffleMode {
    /// Play items strictly in their linear queue order.
    #[default]
    Linear,
    /// Play items using a deterministic shuffled permutation keeping the current item anchored.
    Shuffled,
}

/// Target insertion slot when adding items to a [`WatchQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueInsertPosition {
    /// Insert immediately after the currently playing item (or at index 0 if idle).
    PlayNext,
    /// Append to the end of the queue.
    AppendLast,
    /// Insert at a specific zero-based index (clamped to `len()`).
    AtIndex(usize),
}

/// Single transient video entry inside a [`WatchQueue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    /// Session-unique identifier allowing the same video to be queued multiple times.
    pub queue_item_id: String,
    /// Snapshot of video metadata displayed in the queue drawer.
    pub video: VideoSummary,
    /// Unix epoch seconds when added to the queue.
    pub enqueued_at_unix: i64,
    /// Optional human-readable origin label (such as `"Subscriptions"` or `"Search"`).
    pub source_label: Option<String>,
}

/// Ephemeral, session-scoped watch queue strictly separate from persistent playlists.
///
/// Supports enqueueing next/last, drag-and-drop reordering, cursor navigation, deterministic
/// shuffle/unshuffle without losing the currently playing item, repeat modes, and one-step
/// promotion into a saved local playlist.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WatchQueue {
    items: Vec<QueueItem>,
    current_index: Option<usize>,
    loop_mode: QueueLoopMode,
    shuffle_mode: QueueShuffleMode,
    play_order: Vec<usize>,
    next_seq: u64,
}

impl WatchQueue {
    /// Creates an empty watch queue with linear order and loop disabled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reconstructs a [`WatchQueue`] from persisted session components.
    #[must_use]
    pub fn from_persisted(
        items: Vec<QueueItem>,
        current_index: Option<usize>,
        loop_mode: QueueLoopMode,
        shuffle_mode: QueueShuffleMode,
    ) -> Self {
        let len = items.len();
        let valid_cursor = current_index.filter(|&idx| idx < len);
        let next_seq = (len as u64).saturating_add(1);
        let play_order = (0..len).collect();
        let mut queue = Self {
            items,
            current_index: valid_cursor,
            loop_mode,
            shuffle_mode: QueueShuffleMode::Linear,
            play_order,
            next_seq,
        };
        if matches!(shuffle_mode, QueueShuffleMode::Shuffled) {
            queue.set_shuffle(QueueShuffleMode::Shuffled, 0x9E37_79B9_7F4A_7C15);
        }
        queue
    }

    /// Number of items in the queue.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` when no items are queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Underlying queue items in canonical linear order.
    #[must_use]
    pub fn items(&self) -> &[QueueItem] {
        &self.items
    }

    /// Queue items ordered according to the active [`QueueShuffleMode`].
    #[must_use]
    pub fn ordered_items(&self) -> Vec<&QueueItem> {
        self.play_order
            .iter()
            .filter_map(|&idx| self.items.get(idx))
            .collect()
    }

    /// Currently active item under the playback cursor, if any.
    #[must_use]
    pub fn current(&self) -> Option<&QueueItem> {
        self.current_index.and_then(|idx| self.items.get(idx))
    }

    /// Canonical linear index of the currently active item, if any.
    #[must_use]
    pub const fn current_index(&self) -> Option<usize> {
        self.current_index
    }

    /// Active repeat behavior.
    #[must_use]
    pub const fn loop_mode(&self) -> QueueLoopMode {
        self.loop_mode
    }

    /// Updates repeat behavior.
    pub fn set_loop_mode(&mut self, mode: QueueLoopMode) {
        self.loop_mode = mode;
    }

    /// Active linear/shuffled playback ordering mode.
    #[must_use]
    pub const fn shuffle_mode(&self) -> QueueShuffleMode {
        self.shuffle_mode
    }

    /// Switches between linear and deterministic shuffled order while keeping the current item active.
    pub fn set_shuffle(&mut self, mode: QueueShuffleMode, seed: u64) {
        self.shuffle_mode = mode;
        match mode {
            QueueShuffleMode::Linear => {
                self.play_order = (0..self.items.len()).collect();
            }
            QueueShuffleMode::Shuffled => {
                let mut order: Vec<usize> = (0..self.items.len()).collect();
                if let Some(cur) = self.current_index
                    && let Some(pos) = order.iter().position(|&i| i == cur)
                {
                    order.swap(0, pos);
                }
                let start = usize::from(self.current_index.is_some());
                deterministic_shuffle(&mut order[start..], seed);
                self.play_order = order;
            }
        }
    }

    /// Inserts a single video into the queue and returns its session-unique `queue_item_id`.
    pub fn enqueue(
        &mut self,
        video: VideoSummary,
        position: QueueInsertPosition,
        source_label: Option<String>,
        now_unix: i64,
    ) -> String {
        let insert_idx = self.resolve_insert_index(position);
        let id = self.allocate_item_id();
        self.items.insert(
            insert_idx,
            QueueItem {
                queue_item_id: id.clone(),
                video,
                enqueued_at_unix: now_unix,
                source_label,
            },
        );
        self.on_item_inserted(insert_idx, position);
        if self.current_index.is_none() {
            self.current_index = Some(0);
        }
        id
    }

    /// Inserts a batch of videos in order at `position` and returns their assigned item IDs.
    pub fn enqueue_batch(
        &mut self,
        videos: Vec<VideoSummary>,
        position: QueueInsertPosition,
        source_label: Option<String>,
        now_unix: i64,
    ) -> Vec<String> {
        let mut ids = Vec::with_capacity(videos.len());
        let mut base_idx = self.resolve_insert_index(position);
        for video in videos {
            let slot = match position {
                QueueInsertPosition::AppendLast => QueueInsertPosition::AppendLast,
                QueueInsertPosition::PlayNext | QueueInsertPosition::AtIndex(_) => {
                    let pos = QueueInsertPosition::AtIndex(base_idx);
                    base_idx += 1;
                    pos
                }
            };
            ids.push(self.enqueue(video, slot, source_label.clone(), now_unix));
        }
        ids
    }

    /// Inserts `video` immediately next and moves the cursor to start playing it.
    pub fn play_now(
        &mut self,
        video: VideoSummary,
        source_label: Option<String>,
        now_unix: i64,
    ) -> String {
        let id = self.enqueue(video, QueueInsertPosition::PlayNext, source_label, now_unix);
        if let Some(idx) = self.items.iter().position(|item| item.queue_item_id == id) {
            self.current_index = Some(idx);
        }
        id
    }

    /// Jumps the playback cursor to canonical index `index` and returns that item.
    pub fn jump_to(&mut self, index: usize) -> Option<&QueueItem> {
        if index < self.items.len() {
            self.current_index = Some(index);
            self.items.get(index)
        } else {
            None
        }
    }

    /// Returns the item that would play next without advancing the cursor.
    #[must_use]
    pub fn peek_up_next(&self) -> Option<&QueueItem> {
        let next_idx = self.compute_next_index()?;
        self.items.get(next_idx)
    }

    /// Advances the cursor to the next item according to [`QueueLoopMode`] and shuffle order.
    pub fn advance_next(&mut self) -> Option<&QueueItem> {
        let next_idx = self.compute_next_index()?;
        self.current_index = Some(next_idx);
        self.items.get(next_idx)
    }

    /// Moves the cursor to the previous item according to [`QueueLoopMode`] and shuffle order.
    pub fn step_previous(&mut self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            return None;
        }
        if matches!(self.loop_mode, QueueLoopMode::RepeatOne) {
            return self.current();
        }
        let pos = self.current_play_order_pos()?;
        let prev_pos = if pos > 0 {
            pos - 1
        } else if matches!(self.loop_mode, QueueLoopMode::RepeatAll) {
            self.play_order.len().saturating_sub(1)
        } else {
            return None;
        };
        let target = *self.play_order.get(prev_pos)?;
        self.current_index = Some(target);
        self.items.get(target)
    }

    /// Reorders the item at `from_index` to `to_index` in canonical order while preserving the cursor.
    ///
    /// # Errors
    /// Returns [`ValidationError::OutOfRange`] when either index is outside `0..len()`.
    pub fn reorder(&mut self, from_index: usize, to_index: usize) -> Result<(), ValidationError> {
        let len = self.items.len();
        if from_index >= len {
            return Err(ValidationError::OutOfRange {
                field: "from_index",
                value: i64::try_from(from_index).unwrap_or(i64::MAX),
                min: 0,
                max: i64::try_from(len.saturating_sub(1)).unwrap_or(i64::MAX),
            });
        }
        if to_index >= len {
            return Err(ValidationError::OutOfRange {
                field: "to_index",
                value: i64::try_from(to_index).unwrap_or(i64::MAX),
                min: 0,
                max: i64::try_from(len.saturating_sub(1)).unwrap_or(i64::MAX),
            });
        }
        if from_index == to_index {
            return Ok(());
        }

        let active_id = self.current().map(|item| item.queue_item_id.clone());
        let order_ids: Vec<String> = self
            .play_order
            .iter()
            .filter_map(|&idx| self.items.get(idx).map(|i| i.queue_item_id.clone()))
            .collect();

        let moved = self.items.remove(from_index);
        self.items.insert(to_index, moved);

        self.current_index = active_id
            .as_deref()
            .and_then(|id| self.items.iter().position(|item| item.queue_item_id == id));

        match self.shuffle_mode {
            QueueShuffleMode::Linear => {
                self.play_order = (0..self.items.len()).collect();
            }
            QueueShuffleMode::Shuffled => {
                self.play_order = order_ids
                    .iter()
                    .filter_map(|id| self.items.iter().position(|item| item.queue_item_id == *id))
                    .collect();
            }
        }
        Ok(())
    }

    /// Removes the item at canonical `index`, adjusting cursor and play order cleanly.
    pub fn remove(&mut self, index: usize) -> Option<QueueItem> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
        self.play_order.retain(|&idx| idx != index);
        for slot in &mut self.play_order {
            if *slot > index {
                *slot -= 1;
            }
        }
        self.current_index = match self.current_index {
            None => None,
            Some(_) if self.items.is_empty() => None,
            Some(cur) if cur == index => Some(cur.min(self.items.len().saturating_sub(1))),
            Some(cur) if cur > index => Some(cur - 1),
            Some(cur) => Some(cur),
        };
        Some(removed)
    }

    /// Removes an item by its session-unique `queue_item_id`.
    pub fn remove_by_id(&mut self, queue_item_id: &str) -> Option<QueueItem> {
        let idx = self
            .items
            .iter()
            .position(|item| item.queue_item_id == queue_item_id)?;
        self.remove(idx)
    }

    /// Clears every item and resets the playback cursor.
    pub fn clear(&mut self) {
        self.items.clear();
        self.play_order.clear();
        self.current_index = None;
    }

    /// Removes all queued items except the currently playing item (if any).
    pub fn clear_up_next(&mut self) {
        let Some(cur) = self.current_index else {
            self.clear();
            return;
        };
        if let Some(active) = self.items.get(cur).cloned() {
            self.items.clear();
            self.items.push(active);
            self.play_order = vec![0];
            self.current_index = Some(0);
        } else {
            self.clear();
        }
    }

    /// Converts the current queue items into a persistent local [`PlaylistSummary`] and ordered entries.
    #[must_use]
    pub fn promote_to_playlist(
        &self,
        playlist_id: PlaylistId,
        title: impl Into<String>,
        description: impl Into<String>,
        now_unix: i64,
    ) -> (PlaylistSummary, Vec<PlaylistEntry>) {
        let ordered = self.ordered_items();
        let entries: Vec<PlaylistEntry> = ordered
            .iter()
            .enumerate()
            .map(|(position, item)| PlaylistEntry {
                entry_id: format!(
                    "{}-{position}-{}",
                    playlist_id.as_str(),
                    item.video.id.as_str()
                ),
                video: item.video.clone(),
                position,
                added_at_unix: now_unix,
            })
            .collect();
        let thumbnail_url = entries.first().and_then(|e| e.video.thumbnail_url.clone());
        let summary = PlaylistSummary {
            id: playlist_id,
            title: title.into(),
            description: description.into(),
            item_count: entries.len(),
            thumbnail_url,
            is_local: true,
            is_protected: false,
            updated_at_unix: now_unix,
        };
        (summary, entries)
    }

    fn allocate_item_id(&mut self) -> String {
        self.next_seq = self.next_seq.saturating_add(1);
        format!("q-{}", self.next_seq)
    }

    fn resolve_insert_index(&self, position: QueueInsertPosition) -> usize {
        match position {
            QueueInsertPosition::PlayNext => match self.current_index {
                Some(cur) => (cur + 1).min(self.items.len()),
                None => 0,
            },
            QueueInsertPosition::AppendLast => self.items.len(),
            QueueInsertPosition::AtIndex(idx) => idx.min(self.items.len()),
        }
    }

    fn on_item_inserted(&mut self, insert_idx: usize, position: QueueInsertPosition) {
        if let Some(cur) = self.current_index
            && insert_idx <= cur
        {
            self.current_index = Some(cur + 1);
        }
        for slot in &mut self.play_order {
            if *slot >= insert_idx {
                *slot += 1;
            }
        }
        match self.shuffle_mode {
            QueueShuffleMode::Linear => {
                self.play_order = (0..self.items.len()).collect();
            }
            QueueShuffleMode::Shuffled => {
                if matches!(position, QueueInsertPosition::PlayNext)
                    && let Some(pos) = self.current_play_order_pos()
                {
                    let target = (pos + 1).min(self.play_order.len());
                    self.play_order.insert(target, insert_idx);
                } else {
                    self.play_order.push(insert_idx);
                }
            }
        }
    }

    fn current_play_order_pos(&self) -> Option<usize> {
        let cur = self.current_index?;
        self.play_order.iter().position(|&idx| idx == cur)
    }

    fn compute_next_index(&self) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        if matches!(self.loop_mode, QueueLoopMode::RepeatOne) {
            return self.current_index;
        }
        let pos = self.current_play_order_pos()?;
        let next_pos = pos + 1;
        if next_pos < self.play_order.len() {
            self.play_order.get(next_pos).copied()
        } else if matches!(self.loop_mode, QueueLoopMode::RepeatAll) {
            self.play_order.first().copied()
        } else {
            None
        }
    }
}

/// Deterministic splitmix64-driven Fisher-Yates shuffle (zero external RNG dependency).
fn deterministic_shuffle(slice: &mut [usize], mut state: u64) {
    if slice.len() <= 1 {
        return;
    }
    for i in (1..slice.len()).rev() {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let j = (z as usize) % (i + 1);
        slice.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{ChannelId, VideoId};
    use crate::media::FeedKind;

    fn sample_video(id: &str, title: &str) -> VideoSummary {
        VideoSummary {
            id: VideoId::try_new(id).expect("valid video id"),
            title: title.to_owned(),
            channel_id: ChannelId::try_new("UC_test_channel").expect("valid channel id"),
            channel_name: "Test Channel".to_owned(),
            duration_secs: Some(300),
            view_count: Some(1_000),
            published_unix: Some(1_700_000_000),
            thumbnail_url: None,
            kind: FeedKind::Videos,
            is_live: false,
            is_upcoming: false,
        }
    }

    #[test]
    fn enqueue_next_last_reorder_and_cursor_tracking() {
        let mut q = WatchQueue::new();
        q.enqueue(
            sample_video("vidA", "A"),
            QueueInsertPosition::AppendLast,
            Some("Subscriptions".to_owned()),
            100,
        );
        q.enqueue(
            sample_video("vidC", "C"),
            QueueInsertPosition::AppendLast,
            None,
            101,
        );
        q.enqueue(
            sample_video("vidB", "B"),
            QueueInsertPosition::PlayNext,
            None,
            102,
        );

        let ids: Vec<&str> = q.items().iter().map(|i| i.video.id.as_str()).collect();
        assert_eq!(ids, vec!["vidA", "vidB", "vidC"]);
        assert_eq!(q.current().expect("current").video.id.as_str(), "vidA");

        q.advance_next();
        assert_eq!(q.current().expect("current").video.id.as_str(), "vidB");

        // Move active item B from index 1 to index 2; cursor must follow B.
        q.reorder(1, 2).expect("reorder ok");
        assert_eq!(q.current().expect("current").video.id.as_str(), "vidB");
        assert_eq!(q.current_index(), Some(2));
    }

    #[test]
    fn shuffle_anchors_current_and_loop_modes_behave_cleanly() {
        let mut q = WatchQueue::new();
        for idx in 0..6 {
            q.enqueue(
                sample_video(&format!("v{idx}"), &format!("Video {idx}")),
                QueueInsertPosition::AppendLast,
                None,
                idx,
            );
        }
        q.jump_to(2);
        q.set_shuffle(QueueShuffleMode::Shuffled, 42);
        assert_eq!(q.ordered_items()[0].video.id.as_str(), "v2");
        assert_eq!(q.ordered_items().len(), 6);

        q.set_loop_mode(QueueLoopMode::RepeatOne);
        assert_eq!(
            q.advance_next().expect("repeat one").video.id.as_str(),
            "v2"
        );

        q.set_loop_mode(QueueLoopMode::RepeatAll);
        for _ in 0..6 {
            assert!(q.advance_next().is_some());
        }
        // Wrapped back to start of shuffled play order.
        assert_eq!(q.current().expect("wrapped").video.id.as_str(), "v2");

        q.set_shuffle(QueueShuffleMode::Linear, 0);
        assert_eq!(q.ordered_items()[0].video.id.as_str(), "v0");
    }

    #[test]
    fn promote_to_playlist_and_clear_up_next() {
        let mut q = WatchQueue::new();
        q.enqueue(
            sample_video("v1", "One"),
            QueueInsertPosition::AppendLast,
            None,
            1,
        );
        q.enqueue(
            sample_video("v2", "Two"),
            QueueInsertPosition::AppendLast,
            None,
            2,
        );
        q.enqueue(
            sample_video("v3", "Three"),
            QueueInsertPosition::AppendLast,
            None,
            3,
        );
        q.jump_to(1);

        let (summary, entries) = q.promote_to_playlist(
            PlaylistId::try_new("pl-promoted").expect("valid id"),
            "Study Session",
            "Promoted from queue",
            500,
        );
        assert_eq!(summary.item_count, 3);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[1].video.id.as_str(), "v2");

        q.clear_up_next();
        assert_eq!(q.len(), 1);
        assert_eq!(q.current().expect("kept active").video.id.as_str(), "v2");
    }
}
