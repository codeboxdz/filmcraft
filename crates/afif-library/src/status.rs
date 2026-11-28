//! `<cut>/status.json` (`pipeline.status/1`): what each pipeline stage is doing. Not derived data and
//! not gated; it carries timestamps and says nothing about whether derived files are trustworthy
//! (that is the manifest's job, see [`crate::gate`]).

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::util::{MAX_FILE_BYTES, clip, read_bounded};

/// Error text from a failed stage is cut to this many characters.
const MAX_ERROR_CHARS: usize = 500;

/// One stage's record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StageRecord {
    /// `audio.asr`, `audio.rebuild`, `audio.locate`, `audio.subs`, `audio.vision`.
    pub stage: String,
    /// `queued`, `running`, `done`, `failed`, or `unknown` for anything else.
    pub state: String,
    pub started: Option<String>,
    pub finished: Option<String>,
    /// The pipeline's error text for a failed stage, cut to 500 characters.
    pub error: Option<String>,
    /// The log file, relative to the cut.
    pub log: Option<String>,
    /// The stage's manifest, relative to the cut.
    pub manifest: Option<String>,
}

fn text(rec: &Value, key: &str) -> Option<String> {
    rec.get(key).and_then(Value::as_str).map(clip)
}

/// Reads the stage records, sorted by stage name. A cut with no `status.json` has no records.
///
/// # Errors
/// A sentence when the file exists but cannot be read or has no `stages` object.
pub fn read_status(cut: &Path) -> Result<Vec<StageRecord>, String> {
    let path = cut.join("status.json");
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = read_bounded(&path, MAX_FILE_BYTES)?;
    let v: Value = serde_json::from_slice(&raw).map_err(|e| format!("status.json unreadable ({e})"))?;
    let stages = v.get("stages").and_then(Value::as_object).ok_or_else(|| "status.json has no stages".to_string())?;
    Ok(stages
        .iter()
        .take(64)
        .map(|(name, rec)| StageRecord {
            stage: clip(name),
            state: match rec.get("state").and_then(Value::as_str) {
                Some(s @ ("queued" | "running" | "done" | "failed")) => s.to_string(),
                _ => "unknown".to_string(),
            },
            started: text(rec, "started"),
            finished: text(rec, "finished"),
            error: text(rec, "error").map(|e| e.chars().take(MAX_ERROR_CHARS).collect()),
            log: text(rec, "log"),
            manifest: text(rec, "manifest"),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::read_status;
    use crate::testutil::{TempDir, write};

    // Shape copied from a real cut's status.json (FR S01E04, pipeline.status/1).
    const REAL: &str = r#"{"format":"pipeline.status/1","stages":{
        "audio.rebuild":{"state":"done","started":"2026-11-26T11:42:23Z","finished":"2026-11-26T11:42:23Z","error":null,"log":"pipeline.log","manifest":"audio/derived/manifest.json"},
        "audio.asr":{"state":"done","started":"2026-11-26T11:32:27Z","finished":"2026-11-26T11:42:23Z","error":null,"log":"pipeline.log","manifest":"runs/large-v3/asr.manifest.json"}}}"#;

    #[test]
    fn stages_are_read_and_sorted() {
        let dir = TempDir::new("status");
        write(&dir.path, "status.json", REAL);
        let recs = read_status(&dir.path).expect("reads");
        let names: Vec<&str> = recs.iter().map(|r| r.stage.as_str()).collect();
        assert_eq!(names, ["audio.asr", "audio.rebuild"]);
        assert!(recs.iter().all(|r| r.state == "done"));
        assert_eq!(recs.last().and_then(|r| r.manifest.as_deref()), Some("audio/derived/manifest.json"));
    }

    #[test]
    fn no_file_means_no_records_and_a_corrupt_file_is_an_error() {
        let dir = TempDir::new("status-bad");
        assert_eq!(read_status(&dir.path), Ok(Vec::new()));
        write(&dir.path, "status.json", "{ not json");
        assert!(read_status(&dir.path).is_err());
        write(&dir.path, "status.json", "{\"stages\":3}");
        assert!(read_status(&dir.path).is_err());
    }

    #[test]
    fn an_unknown_state_and_a_long_error_are_contained() {
        let dir = TempDir::new("status-hostile");
        let long = "x".repeat(10_000);
        write(&dir.path, "status.json", &format!("{{\"stages\":{{\"audio.asr\":{{\"state\":\"exploded\",\"error\":\"{long}\"}}}}}}"));
        let recs = read_status(&dir.path).expect("reads");
        assert_eq!(recs.first().map(|r| r.state.as_str()), Some("unknown"));
        assert_eq!(recs.first().and_then(|r| r.error.as_ref()).map(|e| e.chars().count()), Some(500));
    }
}
