//! Three-tier chapter resolver: native markers -> description timestamps -> SponsorBlock chapters.

use std::sync::OnceLock;

use ecclesia_tube_core::Chapter;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::sponsorblock::SponsorChapterSegment;

/// Identifies which tier supplied the resolved chapter list for a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChapterSourceKind {
    /// Chapters extracted natively from player markers or structured metadata.
    Native,
    /// Chapters parsed from timestamp lines in the video description.
    DescriptionTimestamps,
    /// Crowd-sourced chapters provided by SponsorBlock (`category = "chapter"`).
    SponsorBlockChapters,
    /// No chapters were available from any tier.
    #[default]
    None,
}

/// Resolved chapter list paired with its provenance tier.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResolvedChapters {
    /// Which resolution tier produced `chapters`.
    pub source: ChapterSourceKind,
    /// Ordered, deduplicated chapter entries sorted by `start_secs`.
    pub chapters: Vec<Chapter>,
}

/// Resolves chapters using a strict 3-tier priority cascade:
/// 1. `native_chapters` (when non-empty),
/// 2. timestamp lines parsed from `description`,
/// 3. `sponsorblock_chapters` (`category = "chapter"`).
#[must_use]
pub fn resolve_chapters(
    native_chapters: &[Chapter],
    description: &str,
    sponsorblock_chapters: &[SponsorChapterSegment],
) -> ResolvedChapters {
    if !native_chapters.is_empty() {
        return ResolvedChapters {
            source: ChapterSourceKind::Native,
            chapters: normalize_chapters(native_chapters.to_vec()),
        };
    }

    let from_desc = extract_description_chapters(description);
    if !from_desc.is_empty() {
        return ResolvedChapters {
            source: ChapterSourceKind::DescriptionTimestamps,
            chapters: normalize_chapters(from_desc),
        };
    }

    if !sponsorblock_chapters.is_empty() {
        let converted: Vec<Chapter> = sponsorblock_chapters
            .iter()
            .filter(|seg| !seg.title.trim().is_empty() && seg.start_secs >= 0.0)
            .map(|seg| Chapter {
                title: seg.title.trim().to_owned(),
                start_secs: seg.start_secs.floor() as u64,
                thumbnail_url: None,
            })
            .collect();
        if !converted.is_empty() {
            return ResolvedChapters {
                source: ChapterSourceKind::SponsorBlockChapters,
                chapters: normalize_chapters(converted),
            };
        }
    }

    ResolvedChapters::default()
}

/// Extracts chapter timestamps (`M:SS`, `MM:SS`, or `H:MM:SS`) from a video description.
///
/// Supports timestamps at the start of a line (`01:25 - Architecture`, `(01:25) Architecture`)
/// as well as trailing timestamps (`Architecture - 01:25`).
#[must_use]
pub fn extract_description_chapters(description: &str) -> Vec<Chapter> {
    static LEADING_RE: OnceLock<Option<Regex>> = OnceLock::new();
    static TRAILING_RE: OnceLock<Option<Regex>> = OnceLock::new();

    let leading = LEADING_RE
        .get_or_init(|| {
            Regex::new(
                r"^\s*[\(\[]?(?:(\d{1,2}):)?(\d{1,2}):(\d{2})[\)\]]?\s*(?:[-|:•]\s*)?(.+?)\s*$",
            )
            .ok()
        })
        .as_ref();
    let trailing = TRAILING_RE
        .get_or_init(|| {
            Regex::new(
                r"^\s*(.+?)\s*(?:[-|:•]\s*)?[\(\[]?(?:(\d{1,2}):)?(\d{1,2}):(\d{2})[\)\]]?\s*$",
            )
            .ok()
        })
        .as_ref();

    let mut chapters = Vec::new();
    for line in description.lines() {
        if let Some(re) = leading
            && let Some(caps) = re.captures(line)
            && let Some(secs) = parse_hms(caps.get(1).map(|m| m.as_str()), &caps[2], &caps[3])
        {
            let title = clean_chapter_title(&caps[4]);
            if !title.is_empty() {
                chapters.push(Chapter {
                    title,
                    start_secs: secs,
                    thumbnail_url: None,
                });
                continue;
            }
        }
        if let Some(re) = trailing
            && let Some(caps) = re.captures(line)
            && let Some(secs) = parse_hms(caps.get(2).map(|m| m.as_str()), &caps[3], &caps[4])
        {
            let title = clean_chapter_title(&caps[1]);
            if !title.is_empty() {
                chapters.push(Chapter {
                    title,
                    start_secs: secs,
                    thumbnail_url: None,
                });
            }
        }
    }
    chapters
}

/// Finds the index of the active chapter for `position_secs` via binary search.
#[must_use]
pub fn active_chapter_index(chapters: &[Chapter], position_secs: u64) -> Option<usize> {
    if chapters.is_empty() {
        return None;
    }
    let idx = chapters.partition_point(|ch| ch.start_secs <= position_secs);
    idx.checked_sub(1)
}

/// Returns the start timestamp of the next chapter after `position_secs`, if any.
#[must_use]
pub fn next_chapter_start(chapters: &[Chapter], position_secs: u64) -> Option<u64> {
    let idx = chapters.partition_point(|ch| ch.start_secs <= position_secs);
    chapters.get(idx).map(|ch| ch.start_secs)
}

/// Returns the start timestamp of the previous chapter relative to `position_secs`.
///
/// If playback is more than 3 seconds into the current chapter, restarts the current chapter;
/// otherwise steps back to the preceding chapter.
#[must_use]
pub fn previous_chapter_start(chapters: &[Chapter], position_secs: u64) -> Option<u64> {
    let current = active_chapter_index(chapters, position_secs)?;
    let current_start = chapters[current].start_secs;
    if position_secs > current_start.saturating_add(3) || current == 0 {
        Some(current_start)
    } else {
        chapters.get(current - 1).map(|ch| ch.start_secs)
    }
}

fn parse_hms(hours: Option<&str>, mins: &str, secs: &str) -> Option<u64> {
    let h: u64 = match hours {
        Some(raw) => raw.parse().ok()?,
        None => 0,
    };
    let m: u64 = mins.parse().ok()?;
    let s: u64 = secs.parse().ok()?;
    if m >= 60 || s >= 60 {
        return None;
    }
    Some(h * 3600 + m * 60 + s)
}

fn clean_chapter_title(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(['-', ':', '|', '•', ' '])
        .trim_end_matches(['-', ':', '|', '•', ' '])
        .trim()
        .to_owned()
}

fn normalize_chapters(mut chapters: Vec<Chapter>) -> Vec<Chapter> {
    chapters.sort_by_key(|c| c.start_secs);
    chapters.dedup_by_key(|c| c.start_secs);
    chapters
}
