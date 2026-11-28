//! `<cut>/review/dismissed_hits.json`: the false-positive list (`warnwatch.dismissed-hits/1`).
//!
//! An entry holds only the hit's durable ref, never its text (restricted text stays masked).
//! The rules for adding and removing entries live in `afif-review`.

use serde::{Deserialize, Serialize};

use crate::{Extra, extra_is_empty};

/// The `format` value of a dismissed-hits file.
pub const DISMISSED_FORMAT: &str = "warnwatch.dismissed-hits/1";

/// One dismissed suggestion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DismissedHit {
    /// `"hit:<id>"` (a pipeline carry-over id) or the legacy `"hit:<startMs>:<endMs>:<category>"`.
    pub hit_ref: String,
    /// Which list it came from: `"audio"` or `"visual"`.
    pub source: String,
    pub dismissed_ms: i64,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

/// The whole file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DismissedFile {
    pub format: String,
    #[serde(default)]
    pub dismissed: Vec<DismissedHit>,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

impl DismissedFile {
    /// A file holding `dismissed`, with the current format.
    #[must_use]
    pub fn new(dismissed: Vec<DismissedHit>) -> DismissedFile {
        DismissedFile { format: DISMISSED_FORMAT.to_string(), dismissed, extra: Extra::new() }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_file_round_trips_in_warnwatchs_shape() {
        let json = r#"{"format":"warnwatch.dismissed-hits/1","dismissed":[
            {"hit_ref":"hit:hit_a","source":"audio","dismissed_ms":10},
            {"hit_ref":"hit:1000:2000:profanity","source":"visual","dismissed_ms":20}]}"#;
        let file: DismissedFile = serde_json::from_str(json).unwrap();
        assert_eq!(file.dismissed.len(), 2);
        let again = serde_json::to_value(&file).unwrap();
        let original: Value = serde_json::from_str(json).unwrap();
        assert_eq!(again, original);
    }

    #[test]
    fn a_missing_list_is_empty() {
        let file: DismissedFile = serde_json::from_str(r#"{"format":"warnwatch.dismissed-hits/1"}"#).unwrap();
        assert!(file.dismissed.is_empty());
        assert_eq!(DismissedFile::new(vec![]).format, DISMISSED_FORMAT);
    }
}
