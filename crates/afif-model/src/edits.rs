//! `<cut>/review/edits.json`: the AI-edit store (`warnwatch.edits/1`).
//!
//! Ported from the stored shapes of Warnwatch's `edits.rs` (design: `ai-video-edit-design...`
//! §5.1, plus the Frame Editor's `seed_ms`, `seed_state` and `overrides`, and the no-tracking
//! route's `tracking` and `rect`). Field names, order and defaults match it exactly. The tool
//! request (`ToolRequest`, `SourceFingerprint`) and the run manager belong to `afif-edits`.

use serde::{Deserialize, Serialize};

use crate::{Extra, extra_is_empty};

/// The `format` value of an edits file.
pub const EDITS_FORMAT: &str = "warnwatch.edits/1";

/// One edit is one shot, at most 15 s.
pub const MAX_SPAN_MS: i64 = 15_000;

/// The operations an edit can have.
pub const EDIT_OPERATIONS: [&str; 2] = ["remove", "replace"];

/// The human workflow states. `stale` is derived, never stored.
pub const EDIT_STATES: [&str; 6] = ["draft", "seeded", "tracked", "rendered", "accepted", "rejected"];

/// The state an edit is created in.
pub const EDIT_INITIAL_STATE: &str = "draft";

/// The states a human decision can move an edit to.
pub const EDIT_DECISIONS: [&str; 2] = ["accepted", "rejected"];

/// The seed image's gate: `"none"` until the owner accepts the generated seed, then `"accepted"`.
pub const EDIT_SEED_STATES: [&str; 2] = ["none", "accepted"];

fn one() -> i32 {
    1
}

fn default_seed_state() -> String {
    "none".to_string()
}

/// A click point. Coordinates are normalised 0-1 in the frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditPoint {
    pub x: f64,
    pub y: f64,
    /// 1 = include, 0 = exclude.
    #[serde(default = "one")]
    pub label: i32,
}

/// A drag box, normalised 0-1 in the frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditBox {
    pub x: f64,
    pub y: f64,
    pub x2: f64,
    pub y2: f64,
}

/// What to track and remove or replace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditTarget {
    pub id: String,
    #[serde(default)]
    pub prompt: String,
    /// The frame the target is seeded on.
    #[serde(default)]
    pub seed_time_ms: Option<i64>,
    #[serde(default)]
    pub points: Vec<EditPoint>,
    #[serde(default, rename = "box")]
    pub box_: Option<EditBox>,
    #[serde(default)]
    pub dilate_px: Option<u32>,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

/// What goes in for a `replace` edit.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Replacement {
    /// What goes in ("a bottle of soda").
    #[serde(default)]
    pub prompt: Option<String>,
    /// The asset store entry.
    #[serde(default)]
    pub asset_id: Option<String>,
    #[serde(default)]
    pub seed: Option<i64>,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

/// The human decision on a rendered edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditReview {
    /// `"accepted"` or `"rejected"`.
    pub decision: String,
    #[serde(default)]
    pub note: Option<String>,
    pub decided_ms: i64,
}

/// One frame-exact correction the owner made after propagation got a frame wrong. Stored on the
/// parent edit, never an edit of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditOverride {
    /// On the span's pts grid (microseconds, like `span_ms` in this file).
    pub ms: i64,
    #[serde(default)]
    pub prompt: String,
    /// `"draft"` or `"accepted"`.
    pub state: String,
    /// The accepted image, relative to the run dir (for example `seeds/1872100.png`).
    #[serde(default)]
    pub run_file: Option<String>,
}

/// One AI edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub id: String,
    /// Soft link to the annotation this edit belongs to.
    pub annotation_id: String,
    /// Other annotations this one edit also covers. Additive: an old file without it still loads.
    #[serde(default)]
    pub linked_annotation_ids: Vec<String>,
    /// `"remove"` or `"replace"`.
    pub operation: String,
    /// The frames the patch covers; may be wider than the annotation.
    pub span_ms: [i64; 2],
    #[serde(default)]
    pub targets: Vec<EditTarget>,
    /// Null for `remove`; required for `replace`.
    #[serde(default)]
    pub replacement: Option<Replacement>,
    /// The seed frame the Frame Editor picked (pts, inside `span_ms`). Null on edits made by the
    /// AI Editor's box/point flow.
    #[serde(default)]
    pub seed_ms: Option<i64>,
    /// The seed image's human gate: `"none"` or `"accepted"`.
    #[serde(default = "default_seed_state")]
    pub seed_state: String,
    /// Frame-exact corrections.
    #[serde(default)]
    pub overrides: Vec<EditOverride>,
    /// The no-tracking route: `"none"` = the external patcher replaces `rect`, with no tracking
    /// and no masks. Absent or null = the normal tracked route.
    #[serde(default)]
    pub tracking: Option<String>,
    /// The rectangle the no-tracking route replaces, normalised 0-1 as `[x0, y0, x1, y1]`.
    /// Null = the full frame.
    #[serde(default)]
    pub rect: Option<[f64; 4]>,
    /// One of [`EDIT_STATES`].
    pub state: String,
    /// The run being worked on.
    #[serde(default)]
    pub run_id: Option<String>,
    /// The run whose output is current (null before the first render).
    #[serde(default)]
    pub result_run: Option<String>,
    #[serde(default)]
    pub review: Option<EditReview>,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

impl Edit {
    /// The span length; saturating, never negative.
    #[must_use]
    pub fn duration_ms(&self) -> i64 {
        let [start, end] = self.span_ms;
        end.saturating_sub(start).max(0)
    }
}

/// The whole `edits.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditsFile {
    pub format: String,
    #[serde(default)]
    pub edits: Vec<Edit>,
    #[serde(default)]
    pub updated_ms: i64,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

impl EditsFile {
    /// An empty file with the current format.
    #[must_use]
    pub fn empty(now_ms: i64) -> EditsFile {
        EditsFile { format: EDITS_FORMAT.to_string(), edits: Vec::new(), updated_ms: now_ms, extra: Extra::new() }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    // The first shape: an AI Editor edit (box flow), written before the Frame Editor existed.
    const OLD_EDIT: &str = r#"{"format":"warnwatch.edits/1","edits":[{
        "id":"edit_1","annotation_id":"ann_1","operation":"remove","span_ms":[142090,147200],
        "targets":[{"id":"t1","prompt":"cigarette","seed_time_ms":142500,
                    "points":[{"x":0.5,"y":0.4,"label":1}],
                    "box":{"x":0.4,"y":0.3,"x2":0.6,"y2":0.5},"dilate_px":6}],
        "replacement":null,"state":"rendered","run_id":"run_1","result_run":"run_1",
        "review":null,"created_ms":10,"updated_ms":20}],"updated_ms":20}"#;

    #[test]
    fn an_edit_from_before_the_frame_editor_loads_with_defaults() {
        let file: EditsFile = serde_json::from_str(OLD_EDIT).unwrap();
        let e = file.edits.first().unwrap();
        assert_eq!(e.seed_state, "none");
        assert!(e.seed_ms.is_none() && e.overrides.is_empty() && e.linked_annotation_ids.is_empty());
        assert!(e.tracking.is_none() && e.rect.is_none());
        let t = e.targets.first().unwrap();
        assert!(t.box_.is_some());
        assert_eq!(t.points.first().map(|p| p.label), Some(1));
        assert_eq!(e.duration_ms(), 5_110);
    }

    #[test]
    fn the_box_field_keeps_its_disk_name() {
        let file: EditsFile = serde_json::from_str(OLD_EDIT).unwrap();
        let out = serde_json::to_value(&file).unwrap();
        assert!(out["edits"][0]["targets"][0].get("box").is_some());
        assert!(out["edits"][0]["targets"][0].get("box_").is_none());
    }

    #[test]
    fn a_full_edit_round_trips_unchanged() {
        let json = r#"{"format":"warnwatch.edits/1","edits":[{
            "id":"edit_2","annotation_id":"ann_2","linked_annotation_ids":["ann_3"],
            "operation":"replace","span_ms":[1872000,1873000],
            "targets":[],"replacement":{"prompt":"a bottle of soda","asset_id":null,"seed":7},
            "seed_ms":1872100,"seed_state":"accepted",
            "overrides":[{"ms":1872500,"prompt":"fix","state":"accepted","run_file":"seeds/1872500.png"}],
            "tracking":"none","rect":[0.1,0.2,0.6,0.8],"state":"accepted",
            "run_id":"run_2","result_run":"run_2",
            "review":{"decision":"accepted","note":null,"decided_ms":30},
            "created_ms":11,"updated_ms":31}],"updated_ms":31}"#;
        let file: EditsFile = serde_json::from_str(json).unwrap();
        let again = serde_json::to_value(&file).unwrap();
        let original: Value = serde_json::from_str(json).unwrap();
        assert_eq!(again, original);
    }

    #[test]
    fn point_label_defaults_to_include() {
        let p: EditPoint = serde_json::from_str(r#"{"x":0.1,"y":0.2}"#).unwrap();
        assert_eq!(p.label, 1);
    }

    #[test]
    fn unknown_fields_survive_on_edits_and_targets() {
        let json = r#"{"format":"warnwatch.edits/1","edits":[{
            "id":"e","annotation_id":"a","operation":"remove","span_ms":[0,10],
            "targets":[{"id":"t","future_t":true}],"state":"draft","created_ms":1,"updated_ms":1,"future_e":"x"}]}"#;
        let file: EditsFile = serde_json::from_str(json).unwrap();
        let out = serde_json::to_value(&file).unwrap();
        assert_eq!(out["edits"][0]["future_e"], "x");
        assert_eq!(out["edits"][0]["targets"][0]["future_t"], true);
    }

    #[test]
    fn hostile_edits_are_errors_or_clamped_not_panics() {
        // a rect with the wrong arity is an error
        let bad = r#"{"format":"warnwatch.edits/1","edits":[{
            "id":"e","annotation_id":"a","operation":"remove","span_ms":[0,10],
            "rect":[0.1,0.2],"state":"draft","created_ms":1,"updated_ms":1}]}"#;
        assert!(serde_json::from_str::<EditsFile>(bad).is_err());
        // an inverted extreme span has a zero duration
        let mut file: EditsFile = serde_json::from_str(OLD_EDIT).unwrap();
        if let Some(e) = file.edits.first_mut() {
            e.span_ms = [i64::MAX, i64::MIN];
            assert_eq!(e.duration_ms(), 0);
            e.span_ms = [i64::MIN, i64::MAX];
            assert_eq!(e.duration_ms(), i64::MAX);
        }
    }

    #[test]
    fn the_constants_agree_with_each_other() {
        assert!(EDIT_STATES.contains(&EDIT_INITIAL_STATE));
        assert!(EDIT_DECISIONS.iter().all(|d| EDIT_STATES.contains(d)));
        assert_eq!(EditsFile::empty(1).format, EDITS_FORMAT);
        assert_eq!(MAX_SPAN_MS, 15_000);
        assert!(EDIT_OPERATIONS.contains(&"replace") && EDIT_SEED_STATES.contains(&"accepted"));
    }
}
