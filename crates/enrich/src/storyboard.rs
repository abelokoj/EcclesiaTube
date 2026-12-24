//! Seekbar hover-preview storyboard sprite-sheet frame coordinate calculator.

use ecclesia_tube_core::StoryboardSpec;
use serde::{Deserialize, Serialize};

/// Pixel crop rectangle and sheet URL for a single storyboard preview frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryboardFrame {
    /// Resolved URL of the sprite sheet image containing this frame.
    pub sheet_url: String,
    /// Zero-based sprite sheet index.
    pub sheet_index: u32,
    /// Zero-based global frame index across all sheets.
    pub frame_index: u32,
    /// Left crop offset in pixels within the sprite sheet.
    pub src_x: u32,
    /// Top crop offset in pixels within the sprite sheet.
    pub src_y: u32,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

/// Computes sprite-sheet URLs and pixel crop rectangles from a [`StoryboardSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryboardCalculator {
    spec: StoryboardSpec,
}

impl StoryboardCalculator {
    /// Creates a calculator for `spec`.
    #[must_use]
    pub fn new(spec: StoryboardSpec) -> Self {
        Self { spec }
    }

    /// Returns the underlying [`StoryboardSpec`].
    #[must_use]
    pub fn spec(&self) -> &StoryboardSpec {
        &self.spec
    }

    /// Number of preview frames packed into each sprite sheet (`cols * rows`).
    #[must_use]
    pub fn frames_per_sheet(&self) -> u32 {
        self.spec.cols.saturating_mul(self.spec.rows)
    }

    /// Substitutes the sheet index placeholder (`$M` or `{index}`) in the template URL.
    #[must_use]
    pub fn sheet_url(&self, sheet_index: u32) -> String {
        let idx_str = sheet_index.to_string();
        if self.spec.template_url.contains("$M") {
            self.spec.template_url.replace("$M", &idx_str)
        } else if self.spec.template_url.contains("{index}") {
            self.spec.template_url.replace("{index}", &idx_str)
        } else {
            self.spec.template_url.clone()
        }
    }

    /// Calculates the sprite sheet URL and crop coordinates for `position_secs`.
    ///
    /// Returns `None` if `position_secs` is non-finite/negative or the spec has zero dimensions,
    /// columns, rows, or interval.
    #[must_use]
    pub fn frame_at(&self, position_secs: f64) -> Option<StoryboardFrame> {
        if !position_secs.is_finite()
            || position_secs < 0.0
            || self.spec.cols == 0
            || self.spec.rows == 0
            || self.spec.frame_width == 0
            || self.spec.frame_height == 0
            || self.spec.interval_ms == 0
        {
            return None;
        }

        let per_sheet = self.frames_per_sheet();
        if per_sheet == 0 {
            return None;
        }

        let pos_ms = (position_secs * 1000.0).floor() as u64;
        let frame_index = u32::try_from(pos_ms / u64::from(self.spec.interval_ms)).ok()?;
        let sheet_index = frame_index / per_sheet;
        let index_in_sheet = frame_index % per_sheet;
        let col = index_in_sheet % self.spec.cols;
        let row = index_in_sheet / self.spec.cols;

        Some(StoryboardFrame {
            sheet_url: self.sheet_url(sheet_index),
            sheet_index,
            frame_index,
            src_x: col.saturating_mul(self.spec.frame_width),
            src_y: row.saturating_mul(self.spec.frame_height),
            width: self.spec.frame_width,
            height: self.spec.frame_height,
        })
    }
}

/// Parses a pipe-delimited storyboard player spec string (`baseUrl|w#h#count#rows#cols#interval#name#sigh`)
/// and selects the highest-resolution level.
#[must_use]
pub fn parse_player_storyboard_spec(
    raw: &str,
    duration_secs: Option<u64>,
) -> Option<StoryboardSpec> {
    let mut parts = raw.split('|');
    let base_url = parts.next()?.trim();
    if base_url.is_empty() {
        return None;
    }

    let mut best: Option<(u32, StoryboardSpec)> = None;
    for (level_idx, level) in parts.enumerate() {
        let fields: Vec<&str> = level.split('#').collect();
        if fields.len() < 8 {
            continue;
        }
        let Ok(frame_width) = fields[0].parse::<u32>() else {
            continue;
        };
        let Ok(frame_height) = fields[1].parse::<u32>() else {
            continue;
        };
        let Ok(frame_count) = fields[2].parse::<u32>() else {
            continue;
        };
        let Ok(cols) = fields[3].parse::<u32>() else {
            continue;
        };
        let Ok(rows) = fields[4].parse::<u32>() else {
            continue;
        };
        let parsed_interval = fields[5].parse::<u32>().unwrap_or(0);
        let name = fields[6];
        let sigh = fields[7];

        let interval_ms = if parsed_interval > 0 {
            parsed_interval
        } else if let Some(dur) = duration_secs.filter(|d| *d > 0 && frame_count > 0) {
            u32::try_from((dur.saturating_mul(1000)) / u64::from(frame_count))
                .unwrap_or(1_000)
                .max(1)
        } else {
            2_000
        };

        let mut template = base_url.replace("$L", &level_idx.to_string());
        template = template.replace("$N", name);
        if !sigh.is_empty() {
            let sep = if template.contains('?') { '&' } else { '?' };
            template.push(sep);
            template.push_str("sigh=");
            template.push_str(sigh);
        }

        let spec = StoryboardSpec {
            template_url: template,
            frame_width,
            frame_height,
            cols,
            rows,
            interval_ms,
        };
        let area = frame_width.saturating_mul(frame_height);
        if best
            .as_ref()
            .is_none_or(|(best_area, _)| area >= *best_area)
        {
            best = Some((area, spec));
        }
    }

    best.map(|(_, spec)| spec)
}
