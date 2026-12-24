//! WebVTT, timed-text XML (`srv1` / `srv2` / `srv3`), and `json3` transcript parser,
//! search engine, and binary-search active-cue lookup.

use std::ops::Range;

use ecclesia_tube_core::TranscriptCue;
use quick_xml::events::{BytesRef, Event};
use quick_xml::{Reader, XmlVersion};
use serde::{Deserialize, Serialize};

use crate::EnrichError;

/// Single case-insensitive search match inside a [`Transcript`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSearchHit {
    /// Index of the matching cue inside [`Transcript::cues`].
    pub cue_index: usize,
    /// Cue start timestamp in seconds.
    pub start_secs: f64,
    /// Full cue text.
    pub text: String,
    /// Byte range within `text` of the first match (when ASCII-aligned) or `0..0`.
    pub match_range: Range<usize>,
}

/// Ordered timed transcript supporting O(log n) active-cue lookup and full-text search.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    cues: Vec<TranscriptCue>,
}

impl Transcript {
    /// Constructs a normalized [`Transcript`] sorted by `start_secs`, removing empty cues and
    /// collapsing adjacent duplicate auto-caption lines.
    #[must_use]
    pub fn new(mut cues: Vec<TranscriptCue>) -> Self {
        cues.retain(|cue| cue.start_secs.is_finite() && !cue.text.trim().is_empty());
        cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
        let mut deduped: Vec<TranscriptCue> = Vec::with_capacity(cues.len());
        for cue in cues {
            if let Some(prev) = deduped.last_mut()
                && prev.text.eq_ignore_ascii_case(&cue.text)
                && (cue.start_secs - prev.start_secs).abs() < 4.0
            {
                let end = (cue.start_secs + cue.duration_secs.max(0.0))
                    .max(prev.start_secs + prev.duration_secs.max(0.0));
                prev.duration_secs = (end - prev.start_secs).max(0.0);
                continue;
            }
            deduped.push(cue);
        }
        Self { cues: deduped }
    }

    /// Consumes the transcript and returns its owned [`TranscriptCue`] vector.
    #[must_use]
    pub fn into_cues(self) -> Vec<TranscriptCue> {
        self.cues
    }

    /// Returns all cues in ascending chronological order.
    #[must_use]
    pub fn cues(&self) -> &[TranscriptCue] {
        &self.cues
    }

    /// Returns the number of cues in this transcript.
    #[must_use]
    pub fn len(&self) -> usize {
        self.cues.len()
    }

    /// Returns `true` if this transcript contains no cues.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    /// Finds the active cue index at `position_secs` in O(log n) time using binary search.
    #[must_use]
    pub fn active_cue_index(&self, position_secs: f64) -> Option<usize> {
        if !position_secs.is_finite() || position_secs < 0.0 || self.cues.is_empty() {
            return None;
        }
        let candidate = self
            .cues
            .partition_point(|cue| cue.start_secs <= position_secs)
            .checked_sub(1)?;
        let cue = &self.cues[candidate];
        let end = cue.start_secs + cue.duration_secs.max(0.0);
        if cue.duration_secs <= 0.0 || position_secs <= end {
            Some(candidate)
        } else {
            None
        }
    }

    /// Returns the active [`TranscriptCue`] at `position_secs`, if any.
    #[must_use]
    pub fn active_cue(&self, position_secs: f64) -> Option<&TranscriptCue> {
        self.active_cue_index(position_secs)
            .and_then(|idx| self.cues.get(idx))
    }

    /// Searches all cues case-insensitively for `query`.
    #[must_use]
    pub fn search(&self, query: &str) -> Vec<TranscriptSearchHit> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (idx, cue) in self.cues.iter().enumerate() {
            let haystack = cue.text.to_lowercase();
            if let Some(pos) = haystack.find(&needle) {
                let end = pos.saturating_add(needle.len());
                let range = if cue.text.is_char_boundary(pos) && cue.text.is_char_boundary(end) {
                    pos..end
                } else {
                    0..0
                };
                hits.push(TranscriptSearchHit {
                    cue_index: idx,
                    start_secs: cue.start_secs,
                    text: cue.text.clone(),
                    match_range: range,
                });
            }
        }
        hits
    }

    /// Joins all cue lines into a single newline-delimited plain-text document.
    #[must_use]
    pub fn to_plain_text(&self) -> String {
        self.cues
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Downloads and auto-parses a transcript track (WebVTT, timed-text XML, or `json3`) from `url`.
///
/// # Errors
/// Returns [`EnrichError::Network`] or [`EnrichError::Parse`] on transport or parse failure.
pub fn fetch_transcript(agent: &ureq::Agent, url: &str) -> Result<Transcript, EnrichError> {
    let mut response = agent
        .get(url)
        .call()
        .map_err(|err| EnrichError::Network(err.to_string()))?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|err| EnrichError::Network(err.to_string()))?;
    parse_transcript(&body)
}

/// Auto-detects WebVTT, timed-text XML (`srv1`/`srv2`/`srv3`), or `json3` and parses into a
/// [`Transcript`].
///
/// # Errors
/// Returns [`EnrichError::Parse`] or [`EnrichError::Format`] if the input cannot be parsed.
pub fn parse_transcript(raw: &str) -> Result<Transcript, EnrichError> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(Transcript::default());
    }
    if trimmed.starts_with('{') {
        return parse_json3_transcript(trimmed);
    }
    if trimmed.starts_with("WEBVTT") || trimmed.contains("-->") && !trimmed.starts_with('<') {
        return Ok(parse_webvtt(trimmed));
    }
    if trimmed.starts_with('<') {
        return parse_timedtext_xml(trimmed);
    }
    Err(EnrichError::Format(
        "unrecognized transcript document format".to_owned(),
    ))
}

/// Parses a WebVTT (or SRT-style `-->`) caption file into a [`Transcript`].
#[must_use]
pub fn parse_webvtt(vtt: &str) -> Transcript {
    let normalized = vtt.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let lines: Vec<&str> = normalized.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim();
        if let Some((start_secs, end_secs)) = parse_vtt_timing_line(line) {
            i += 1;
            let mut body_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                let cleaned = clean_cue_text(lines[i]);
                if !cleaned.is_empty() {
                    body_lines.push(cleaned);
                }
                i += 1;
            }
            let text = body_lines.join(" ");
            if !text.is_empty() {
                let duration_secs = (end_secs - start_secs).max(0.0);
                cues.push(TranscriptCue {
                    start_secs,
                    duration_secs,
                    text,
                });
            }
        } else {
            i += 1;
        }
    }

    Transcript::new(cues)
}

/// Parses YouTube timed-text XML (`srv1` `<transcript><text>`, `srv2` `<timedtext><text>`,
/// and `srv3` `<timedtext><body><p>`) into a [`Transcript`].
///
/// # Errors
/// Returns [`EnrichError::Format`] if XML parsing fails.
pub fn parse_timedtext_xml(xml: &str) -> Result<Transcript, EnrichError> {
    let mut reader = Reader::from_str(xml);
    let mut cues = Vec::new();

    let mut in_cue = false;
    let mut cue_start_secs: f64 = 0.0;
    let mut cue_duration_secs: f64 = 0.0;
    let mut cue_text = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let qname = e.name();
                let tag = qname.as_ref();
                if tag == "text" || tag == "p" {
                    let mut start = None;
                    let mut dur = None;
                    for attr in e.attributes().flatten() {
                        let key = attr.key.as_ref();
                        let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) else {
                            continue;
                        };
                        match key {
                            "start" => {
                                start = val.parse::<f64>().ok();
                            }
                            "dur" => {
                                dur = val.parse::<f64>().ok();
                            }
                            "t" => {
                                start = val.parse::<f64>().ok().map(|ms| ms / 1000.0);
                            }
                            "d" => {
                                dur = val.parse::<f64>().ok().map(|ms| ms / 1000.0);
                            }
                            _ => {}
                        }
                    }
                    if let Some(s) = start {
                        in_cue = true;
                        cue_start_secs = s;
                        cue_duration_secs = dur.unwrap_or(0.0);
                        cue_text.clear();
                    }
                }
            }
            Ok(Event::Text(ref e)) if in_cue => {
                cue_text.push_str(&e.xml10_content());
            }
            Ok(Event::CData(ref e)) if in_cue => {
                cue_text.push_str(&e.xml10_content());
            }
            Ok(Event::GeneralRef(ref e)) if in_cue => {
                append_xml_ref(&mut cue_text, e);
            }
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let tag = qname.as_ref();
                if (tag == "text" || tag == "p") && in_cue {
                    let cleaned = clean_cue_text(&cue_text);
                    if !cleaned.is_empty() {
                        cues.push(TranscriptCue {
                            start_secs: cue_start_secs,
                            duration_secs: cue_duration_secs.max(0.0),
                            text: cleaned,
                        });
                    }
                    in_cue = false;
                    cue_text.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(EnrichError::Format(format!("timedtext xml error: {err}"))),
            _ => {}
        }
    }

    Ok(Transcript::new(cues))
}

#[derive(Debug, Deserialize)]
struct Json3Document {
    #[serde(default)]
    events: Vec<Json3Event>,
}

#[derive(Debug, Deserialize)]
struct Json3Event {
    #[serde(rename = "tStartMs")]
    t_start_ms: Option<f64>,
    #[serde(rename = "dDurationMs")]
    d_duration_ms: Option<f64>,
    #[serde(default)]
    segs: Vec<Json3Segment>,
}

#[derive(Debug, Deserialize)]
struct Json3Segment {
    #[serde(default)]
    utf8: String,
}

/// Parses YouTube `json3` timed-text JSON into a [`Transcript`].
///
/// # Errors
/// Returns [`EnrichError::Parse`] if JSON decoding fails.
pub fn parse_json3_transcript(json: &str) -> Result<Transcript, EnrichError> {
    let doc: Json3Document = serde_json::from_str(json)?;
    let mut cues = Vec::with_capacity(doc.events.len());
    for event in doc.events {
        let Some(start_ms) = event.t_start_ms else {
            continue;
        };
        let raw_text: String = event.segs.into_iter().map(|s| s.utf8).collect();
        let cleaned = clean_cue_text(&raw_text);
        if cleaned.is_empty() {
            continue;
        }
        cues.push(TranscriptCue {
            start_secs: (start_ms / 1000.0).max(0.0),
            duration_secs: (event.d_duration_ms.unwrap_or(0.0) / 1000.0).max(0.0),
            text: cleaned,
        });
    }
    Ok(Transcript::new(cues))
}

fn parse_vtt_timing_line(line: &str) -> Option<(f64, f64)> {
    let (lhs, rhs) = line.split_once("-->")?;
    let start = parse_vtt_timestamp(lhs.trim())?;
    let end_token = rhs.split_whitespace().next()?;
    let end = parse_vtt_timestamp(end_token)?;
    Some((start, end))
}

fn parse_vtt_timestamp(token: &str) -> Option<f64> {
    let normalized = token.replace(',', ".");
    let parts: Vec<&str> = normalized.split(':').collect();
    match parts.as_slice() {
        [mm, ss] => {
            let m: f64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            Some(m * 60.0 + s)
        }
        [hh, mm, ss] => {
            let h: f64 = hh.parse().ok()?;
            let m: f64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + s)
        }
        _ => None,
    }
}

fn clean_cue_text(raw: &str) -> String {
    let mut stripped = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }
    let decoded = decode_basic_entities(&stripped);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_basic_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

fn append_xml_ref(out: &mut String, reference: &BytesRef<'_>) {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        out.push(ch);
        return;
    }
    match reference.as_ref() {
        "amp" => out.push('&'),
        "lt" => out.push('<'),
        "gt" => out.push('>'),
        "quot" => out.push('"'),
        "apos" => out.push('\''),
        "nbsp" => out.push(' '),
        other => {
            out.push('&');
            out.push_str(other);
            out.push(';');
        }
    }
}
