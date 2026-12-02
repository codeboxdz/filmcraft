//! Bounded reads and number checks shared by the readers. Everything here treats its input as hostile.

use std::io::Read;
use std::path::{Path, PathBuf};

use afif_time::Ms;
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

/// A path that serializes as text (lossily for a non-UTF-8 name), so a strange file name can never
/// make the control channel or a view-model fail to serialize. Use [`CutPath::as_path`] to open it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct CutPath(PathBuf);

impl CutPath {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }

    /// The real path, for opening files.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    /// The path as text for display.
    #[must_use]
    pub fn display_string(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Serialize for CutPath {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.to_string_lossy())
    }
}

/// The largest file any reader will load. Derived files are a few hundred KB; this only stops a
/// corrupt or malicious file from eating memory.
pub(crate) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Longest string kept from a file (everything longer is cut, never rejected).
pub(crate) const MAX_STRING_CHARS: usize = 4000;

/// A time in a file above this (about 115 days, in milliseconds) is treated as garbage.
const MAX_MS: f64 = 10_000_000_000.0;

/// The file name only, so error messages do not carry whole paths.
pub(crate) fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Reads at most `max` bytes; a longer file is an error (not truncated, truncated JSON would lie).
pub(crate) fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", file_label(path)))?;
    let mut buf = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut buf).map_err(|e| format!("{}: {e}", file_label(path)))?;
    if u64::try_from(buf.len()).unwrap_or(u64::MAX) > max {
        return Err(format!("{}: larger than {} MiB, not read", file_label(path), max / (1024 * 1024)));
    }
    Ok(buf)
}

/// Seconds from a file to whole milliseconds. `None` for NaN, infinity, negatives and absurd values.
pub(crate) fn secs_to_ms(secs: f64) -> Option<Ms> {
    if secs.is_finite() && (0.0..=MAX_MS / 1000.0).contains(&secs) { Some((secs * 1000.0).round() as Ms) } else { None }
}

/// Milliseconds from a file (integer or float). `None` outside `0..=MAX_MS`.
pub(crate) fn ms_of(v: &Value) -> Option<Ms> {
    let f = v.as_f64()?;
    if f.is_finite() && (0.0..=MAX_MS).contains(&f) { Some(f.round() as Ms) } else { None }
}

/// Cuts a string to `MAX_STRING_CHARS` characters.
pub(crate) fn clip(s: &str) -> String {
    s.chars().take(MAX_STRING_CHARS).collect()
}

pub(crate) fn str_of(o: &Map<String, Value>, key: &str) -> Option<String> {
    o.get(key).and_then(Value::as_str).map(clip)
}

pub(crate) fn bool_of(o: &Map<String, Value>, key: &str) -> bool {
    o.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// The strings of an array field; anything else in it is ignored. At most 256 are kept.
pub(crate) fn str_list(o: &Map<String, Value>, key: &str) -> Vec<String> {
    o.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).take(256).map(clip).collect()).unwrap_or_default()
}

/// A non-negative integer field, saturated into `u32`.
pub(crate) fn count_of(o: &Map<String, Value>, key: &str) -> Option<u32> {
    o.get(key).and_then(Value::as_u64).map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// A severity or tier: only 1 to 4 is meaningful.
pub(crate) fn tier_of(o: &Map<String, Value>, key: &str) -> Option<u8> {
    o.get(key).and_then(Value::as_u64).and_then(|n| u8::try_from(n).ok()).filter(|n| (1..=4).contains(n))
}

#[cfg(test)]
mod tests {
    use super::{clip, ms_of, secs_to_ms};
    use serde_json::json;

    #[test]
    fn hostile_times_are_rejected_not_wrapped() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.001, 1e300] {
            assert_eq!(secs_to_ms(bad), None, "{bad}");
        }
        assert_eq!(secs_to_ms(147.46), Some(147_460));
        assert_eq!(ms_of(&json!(825_170)), Some(825_170));
        assert_eq!(ms_of(&json!(-1)), None);
        assert_eq!(ms_of(&json!("5")), None);
        assert_eq!(ms_of(&json!(1e30)), None);
    }

    #[test]
    fn clip_cuts_on_characters_not_bytes() {
        let long = "é".repeat(5000);
        assert_eq!(clip(&long).chars().count(), 4000);
    }
}
