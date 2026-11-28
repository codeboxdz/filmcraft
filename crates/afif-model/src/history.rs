//! `<cut>/review/history/ops-YYYYMMDD.jsonl`: one JSON line per committed change.
//!
//! Warnwatch's line format, kept exactly:
//! `{"ms":…, "op":"create"|"update"|"delete"|"undo", "id":"ann_…", "before":{…}|null,
//!   "after":{…}|null, "undoOf":"ops-YYYYMMDD.jsonl:LINE_NO"}` (`undoOf` on undo lines only).
//!
//! Redo adds one optional field, `redoOf`, and is written as an ordinary `create`, `update` or
//! `delete` line that re-applies the undone change. Warnwatch skips unknown fields, treats such a
//! line as a normal change and can undo it, so both apps keep working on one history. The redo
//! rules themselves live in `afif-review`; see `docs/decisions.md` (D19).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::annotations::Annotation;

/// The operation a history line records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOp {
    Create,
    Update,
    Delete,
    Undo,
    /// Any other value in a file. Readers skip such lines; it is never written.
    #[serde(other)]
    Unknown,
}

impl HistoryOp {
    /// True for the three ops that change the annotation set (the undoable ones).
    #[must_use]
    pub fn is_change(self) -> bool {
        matches!(self, HistoryOp::Create | HistoryOp::Update | HistoryOp::Delete)
    }
}

/// One line of an ops file. `before` and `after` stay raw JSON so that one odd annotation in an old
/// line never makes the line (or the history) unreadable; use the accessors to get typed values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryLine {
    #[serde(default)]
    pub ms: i64,
    pub op: HistoryOp,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub before: Option<Value>,
    #[serde(default)]
    pub after: Option<Value>,
    /// `"ops-YYYYMMDD.jsonl:LINE_NO"` (1-based) of the line this undo line reverses.
    #[serde(rename = "undoOf", default, skip_serializing_if = "Option::is_none")]
    pub undo_of: Option<String>,
    /// Same reference format: the undo line this change re-applies (Afif redo only).
    #[serde(rename = "redoOf", default, skip_serializing_if = "Option::is_none")]
    pub redo_of: Option<String>,
}

impl HistoryLine {
    /// The annotation before the change, if present and well-formed.
    #[must_use]
    pub fn before_annotation(&self) -> Option<Annotation> {
        annotation_from(self.before.as_ref())
    }

    /// The annotation after the change, if present and well-formed.
    #[must_use]
    pub fn after_annotation(&self) -> Option<Annotation> {
        annotation_from(self.after.as_ref())
    }
}

fn annotation_from(v: Option<&Value>) -> Option<Annotation> {
    let v = v.filter(|v| !v.is_null())?;
    serde_json::from_value(v.clone()).ok()
}

/// Format an `undoOf` / `redoOf` reference: `"<ops file name>:<1-based line number>"`.
#[must_use]
pub fn format_line_ref(file_name: &str, line_no: usize) -> String {
    format!("{file_name}:{line_no}")
}

/// Parse a line reference into (ops file name, 1-based line number). `None` when malformed.
#[must_use]
pub fn parse_line_ref(r: &str) -> Option<(&str, usize)> {
    let (file, line) = r.rsplit_once(':')?;
    let n: usize = line.parse().ok()?;
    (!file.is_empty() && n >= 1).then_some((file, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREATE: &str = r#"{"ms":1788000000000,"op":"create","id":"ann_1","before":null,
        "after":{"id":"ann_1","span_ms":[147460,147700],"topic":{"slug":"language.profanity","tier":1,"count":1},
                 "state":"draft","created_ms":1788000000000,"updated_ms":1788000000000}}"#;

    #[test]
    fn a_create_line_parses_with_a_typed_after() {
        let line: HistoryLine = serde_json::from_str(CREATE).unwrap();
        assert_eq!(line.op, HistoryOp::Create);
        assert!(line.op.is_change());
        assert!(line.before_annotation().is_none());
        let after = line.after_annotation().unwrap();
        assert_eq!(after.span_ms, [147_460, 147_700]);
        assert_eq!(line.undo_of, None);
    }

    #[test]
    fn an_undo_line_keeps_its_camel_case_reference() {
        let json = r#"{"ms":5,"op":"undo","id":"undo_ops-20261126.jsonl_3","before":null,"after":null,
                       "undoOf":"ops-20261126.jsonl:3"}"#;
        let line: HistoryLine = serde_json::from_str(json).unwrap();
        assert_eq!(line.op, HistoryOp::Undo);
        assert!(!line.op.is_change());
        let out = serde_json::to_string(&line).unwrap();
        assert!(out.contains("\"undoOf\":\"ops-20261126.jsonl:3\""), "{out}");
        assert!(!out.contains("redoOf"), "{out}");
    }

    #[test]
    fn a_redo_is_an_ordinary_change_line_with_a_back_reference() {
        let mut line: HistoryLine = serde_json::from_str(CREATE).unwrap();
        line.redo_of = Some(format_line_ref("ops-20261126.jsonl", 4));
        let out = serde_json::to_string(&line).unwrap();
        assert!(out.contains("\"redoOf\":\"ops-20261126.jsonl:4\""), "{out}");
        let back: HistoryLine = serde_json::from_str(&out).unwrap();
        assert_eq!(back.op, HistoryOp::Create);
        assert_eq!(back.redo_of.as_deref(), Some("ops-20261126.jsonl:4"));
    }

    #[test]
    fn an_unknown_op_is_readable_and_not_a_change() {
        let line: HistoryLine = serde_json::from_str(r#"{"op":"merge","id":"x"}"#).unwrap();
        assert_eq!(line.op, HistoryOp::Unknown);
        assert!(!line.op.is_change());
        assert_eq!(line.ms, 0);
    }

    #[test]
    fn a_malformed_annotation_in_a_line_is_none_not_an_error() {
        let line: HistoryLine = serde_json::from_str(r#"{"op":"update","id":"x","before":{"id":1},"after":null}"#).unwrap();
        assert!(line.before_annotation().is_none());
        assert!(line.after_annotation().is_none());
    }

    #[test]
    fn line_references_round_trip_and_reject_garbage() {
        let r = format_line_ref("ops-20261126.jsonl", 12);
        assert_eq!(parse_line_ref(&r), Some(("ops-20261126.jsonl", 12)));
        assert_eq!(parse_line_ref("ops-20261126.jsonl:0"), None);
        assert_eq!(parse_line_ref("ops-20261126.jsonl:-1"), None);
        assert_eq!(parse_line_ref("ops-20261126.jsonl"), None);
        assert_eq!(parse_line_ref(":3"), None);
        assert_eq!(parse_line_ref("ops-20261126.jsonl:99999999999999999999999"), None);
    }
}
