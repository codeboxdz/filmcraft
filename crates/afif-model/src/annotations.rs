//! `<cut>/review/annotations.json`: the human truth layer (`warnwatch.annotations/1`).
//!
//! Ported from Warnwatch's `annotations.rs`. Field names, order and defaults match it exactly.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Extra, extra_is_empty};

/// The `format` value of an annotations file.
pub const ANNOTATIONS_FORMAT: &str = "warnwatch.annotations/1";

/// The author written on annotations when the file does not say.
pub const DEFAULT_AUTHOR: &str = "owner";

/// locale -> text. `None` or a missing key means "pending translation".
pub type LocaleText = BTreeMap<String, Option<String>>;

/// The annotation workflow state (`state` on disk is the snake_case string).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Draft,
    NeedsReview,
    NeedsChanges,
    Validated,
    Disputed,
}

impl State {
    /// Every state, in workflow order.
    pub const ALL: [State; 5] = [State::Draft, State::NeedsReview, State::NeedsChanges, State::Validated, State::Disputed];

    /// The on-disk string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            State::Draft => "draft",
            State::NeedsReview => "needs_review",
            State::NeedsChanges => "needs_changes",
            State::Validated => "validated",
            State::Disputed => "disputed",
        }
    }

    /// Parse the on-disk string; `None` for anything else.
    #[must_use]
    pub fn parse(s: &str) -> Option<State> {
        State::ALL.into_iter().find(|st| st.as_str() == s)
    }
}

/// Which stream carries the content (`modality` on disk is the lowercase string).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Modality {
    Audio,
    Visual,
    Both,
}

impl Modality {
    /// Every modality.
    pub const ALL: [Modality; 3] = [Modality::Audio, Modality::Visual, Modality::Both];

    /// The on-disk string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Modality::Audio => "audio",
            Modality::Visual => "visual",
            Modality::Both => "both",
        }
    }

    /// Parse the on-disk string; `None` for anything else (including the empty string).
    #[must_use]
    pub fn parse(s: &str) -> Option<Modality> {
        Modality::ALL.into_iter().find(|m| m.as_str() == s)
    }
}

/// The one topic of an annotation. `tier` is the spec's severity 1-4 (the pipeline's name for it);
/// it is renamed `severity` only at the export boundary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TopicValue {
    pub slug: String,
    pub tier: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// One human annotation: its own span, one topic, soft evidence links.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: String,
    /// Per cut, always.
    #[serde(default)]
    pub cut: String,
    pub span_ms: [i64; 2],
    #[serde(default)]
    pub global: bool,
    pub topic: TopicValue,
    /// Durable `hit:` refs. Events are not linked (summary layer).
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub evidence_changed: bool,
    /// At most 140 characters when set; required in the export for the cut locale.
    #[serde(default)]
    pub description: LocaleText,
    /// Optional longer text, spoilers allowed, hidden by default.
    #[serde(default)]
    pub detail: LocaleText,
    #[serde(default)]
    pub counterpart: Option<String>,
    /// `"audio"`, `"visual"` or `"both"`; the annotation's value wins at export.
    #[serde(default)]
    pub modality: String,
    /// True once the human sets the modality by hand.
    #[serde(default)]
    pub modality_override: bool,
    pub state: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default)]
    pub reviewed_ms: Option<i64>,
    #[serde(default = "default_author")]
    pub created_by: String,
    #[serde(default)]
    pub reviewed_by: Option<String>,
    /// The closed tag list (spec §5).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

fn default_author() -> String {
    DEFAULT_AUTHOR.to_string()
}

impl Annotation {
    /// The typed state, or `None` when the file holds an unknown value.
    #[must_use]
    pub fn state_kind(&self) -> Option<State> {
        State::parse(&self.state)
    }

    /// The typed modality, or `None` when empty or unknown.
    #[must_use]
    pub fn modality_kind(&self) -> Option<Modality> {
        Modality::parse(&self.modality)
    }

    /// The span's start (first frame or sound).
    #[must_use]
    pub fn start_ms(&self) -> i64 {
        let [start, _] = self.span_ms;
        start
    }

    /// The span's end.
    #[must_use]
    pub fn end_ms(&self) -> i64 {
        let [_, end] = self.span_ms;
        end
    }

    /// The span length; saturating, and never negative for a hostile inverted span.
    #[must_use]
    pub fn duration_ms(&self) -> i64 {
        self.end_ms().saturating_sub(self.start_ms()).max(0)
    }
}

fn default_taxonomy_version() -> String {
    afif_taxonomy::TAXONOMY_VERSION.to_string()
}

/// The whole `annotations.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnnotationsFile {
    /// [`ANNOTATIONS_FORMAT`].
    pub format: String,
    #[serde(default)]
    pub cut: String,
    #[serde(default = "default_taxonomy_version")]
    pub taxonomy_version: String,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    #[serde(default)]
    pub updated_ms: i64,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

impl AnnotationsFile {
    /// An empty file for `cut` (what Warnwatch creates in memory when none exists yet).
    #[must_use]
    pub fn empty(cut: &str, now_ms: i64) -> AnnotationsFile {
        AnnotationsFile {
            format: ANNOTATIONS_FORMAT.to_string(),
            cut: cut.to_string(),
            taxonomy_version: default_taxonomy_version(),
            annotations: Vec::new(),
            updated_ms: now_ms,
            extra: Extra::new(),
        }
    }

    /// True when `format` is the one this version reads and writes.
    #[must_use]
    pub fn format_is_supported(&self) -> bool {
        self.format == ANNOTATIONS_FORMAT
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    // Shape and span values come from Warnwatch's own annotation tests.
    const SAMPLE: &str = r#"{
      "format": "warnwatch.annotations/1",
      "cut": "en",
      "taxonomy_version": "0.2",
      "annotations": [
        {
          "id": "ann_1788000000000_1a2b",
          "cut": "en",
          "span_ms": [147460, 147700],
          "global": false,
          "topic": { "slug": "language.profanity", "tier": 1, "count": 1 },
          "evidence": ["hit:hit_a"],
          "evidence_changed": false,
          "description": { "en": "Swearing and strong language", "fr": null },
          "detail": {},
          "counterpart": null,
          "modality": "audio",
          "modality_override": false,
          "state": "draft",
          "created_ms": 1788000000000,
          "updated_ms": 1788000000000,
          "reviewed_ms": null,
          "created_by": "owner",
          "reviewed_by": null,
          "tags": []
        }
      ],
      "updated_ms": 1788000000000
    }"#;

    #[test]
    fn a_warnwatch_shaped_file_round_trips_unchanged() {
        let file: AnnotationsFile = serde_json::from_str(SAMPLE).unwrap();
        assert!(file.format_is_supported());
        assert_eq!(file.annotations.len(), 1);
        let again = serde_json::to_value(&file).unwrap();
        let original: Value = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(again, original);
    }

    #[test]
    fn an_old_minimal_annotation_gets_the_defaults() {
        let json = r#"{"format":"warnwatch.annotations/1","annotations":[
            {"id":"ann_1","span_ms":[1000,2000],"topic":{"slug":"sex.nudity","tier":4},
             "state":"validated","created_ms":5,"updated_ms":6}]}"#;
        let file: AnnotationsFile = serde_json::from_str(json).unwrap();
        assert_eq!(file.taxonomy_version, afif_taxonomy::TAXONOMY_VERSION);
        let a = file.annotations.first().unwrap();
        assert_eq!(a.created_by, "owner");
        assert_eq!(a.cut, "");
        assert!(a.evidence.is_empty() && a.tags.is_empty());
        assert_eq!(a.modality_kind(), None);
        assert_eq!(a.state_kind(), Some(State::Validated));
        assert_eq!(a.topic.count, None);
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let json = r#"{"format":"warnwatch.annotations/1","future_top":{"a":1},"annotations":[
            {"id":"ann_1","span_ms":[0,10],"topic":{"slug":"sex.nudity","tier":2},
             "state":"draft","created_ms":1,"updated_ms":1,"future_field":[1,2,3]}]}"#;
        let file: AnnotationsFile = serde_json::from_str(json).unwrap();
        let out = serde_json::to_value(&file).unwrap();
        assert_eq!(out["future_top"]["a"], 1);
        assert_eq!(out["annotations"][0]["future_field"][2], 3);
    }

    #[test]
    fn hostile_values_are_errors_not_panics() {
        // tier 300 does not fit a u8
        let bad_tier = r#"{"format":"warnwatch.annotations/1","annotations":[
            {"id":"a","span_ms":[0,1],"topic":{"slug":"x.y","tier":300},"state":"draft","created_ms":0,"updated_ms":0}]}"#;
        assert!(serde_json::from_str::<AnnotationsFile>(bad_tier).is_err());
        // a span with the wrong arity
        let bad_span = r#"{"format":"warnwatch.annotations/1","annotations":[
            {"id":"a","span_ms":[0],"topic":{"slug":"x.y","tier":1},"state":"draft","created_ms":0,"updated_ms":0}]}"#;
        assert!(serde_json::from_str::<AnnotationsFile>(bad_span).is_err());
    }

    #[test]
    fn an_unknown_state_still_loads_and_has_no_typed_kind() {
        let json = r#"{"format":"warnwatch.annotations/1","annotations":[
            {"id":"a","span_ms":[0,1],"topic":{"slug":"x.y","tier":1},"state":"pending","created_ms":0,"updated_ms":0}]}"#;
        let file: AnnotationsFile = serde_json::from_str(json).unwrap();
        assert_eq!(file.annotations.first().unwrap().state_kind(), None);
    }

    #[test]
    fn duration_survives_inverted_and_extreme_spans() {
        let mut a: Annotation = serde_json::from_str::<AnnotationsFile>(SAMPLE).unwrap().annotations.remove(0);
        assert_eq!(a.duration_ms(), 240);
        a.span_ms = [500, 100];
        assert_eq!(a.duration_ms(), 0);
        a.span_ms = [i64::MIN, i64::MAX];
        assert_eq!(a.duration_ms(), i64::MAX);
    }

    #[test]
    fn state_and_modality_round_trip_their_strings() {
        for s in State::ALL {
            assert_eq!(State::parse(s.as_str()), Some(s));
        }
        for m in Modality::ALL {
            assert_eq!(Modality::parse(m.as_str()), Some(m));
        }
        assert_eq!(State::parse("Draft"), None);
        assert_eq!(Modality::parse(""), None);
    }

    #[test]
    fn an_empty_file_has_the_current_format_and_versions() {
        let f = AnnotationsFile::empty("fr", 42);
        assert!(f.format_is_supported());
        assert_eq!((f.cut.as_str(), f.updated_ms), ("fr", 42));
        assert_eq!(f.taxonomy_version, afif_taxonomy::TAXONOMY_VERSION);
    }
}
