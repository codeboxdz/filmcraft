//! Bounded, atomic reads and writes for review files. No review code reads or writes a file any
//! other way.
//!
//! Writes are atomic: write to a temp file in the same directory, fsync, rename. A history append
//! is fsync'd too. Readers treat the input as hostile: a size cap, and a JSON parse error becomes a
//! [`ReviewError::Json`] instead of a panic.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Result, ReviewError};

/// The largest review JSON file read into memory (4 MiB, enough for a long, heavily annotated cut).
pub const MAX_REVIEW_BYTES: u64 = 4 * 1024 * 1024;

/// `<cut>/review/`.
#[must_use]
pub fn review_dir(cut_dir: &Path) -> PathBuf {
    cut_dir.join("review")
}

/// `<cut>/review/annotations.json`.
#[must_use]
pub fn annotations_path(cut_dir: &Path) -> PathBuf {
    review_dir(cut_dir).join("annotations.json")
}

/// `<cut>/review/dismissed_hits.json`.
#[must_use]
pub fn dismissed_path(cut_dir: &Path) -> PathBuf {
    review_dir(cut_dir).join("dismissed_hits.json")
}

/// `<cut>/review/history/`.
#[must_use]
pub fn history_dir(cut_dir: &Path) -> PathBuf {
    review_dir(cut_dir).join("history")
}

/// `<cut>/review/history/ops-YYYYMMDD.jsonl` for a UTC millisecond timestamp.
#[must_use]
pub fn ops_file_name(ms: i64) -> String {
    let (y, m, d) = ymd_utc(ms);
    format!("ops-{y:04}{m:02}{d:02}.jsonl")
}

/// Read a JSON file with a size cap. `Ok(None)` when the file does not exist.
pub fn read_json<T: DeserializeOwned>(path: &Path, max_bytes: u64) -> Result<Option<T>> {
    let bytes = match read_bounded(path, max_bytes)? {
        Some(b) => b,
        None => return Ok(None),
    };
    let value = serde_json::from_slice(&bytes).map_err(|source| ReviewError::Json { path: path.to_path_buf(), source })?;
    Ok(Some(value))
}

/// Write a JSON file atomically (pretty-printed, trailing newline, like Warnwatch).
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|source| ReviewError::Json { path: path.to_path_buf(), source })?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

/// Refuse a path whose `review/` ancestor is a symlink. Walking stops at `review` so an unrelated
/// symlink higher up (for example a platform's `/tmp`) does not reject an ordinary write.
fn refuse_symlinked_review_ancestors(path: &Path) -> Result<()> {
    let mut dir = path.parent();
    while let Some(part) = dir {
        if let Ok(meta) = std::fs::symlink_metadata(part) {
            if meta.file_type().is_symlink() {
                return Err(ReviewError::Write {
                    path: path.to_path_buf(),
                    source: std::io::Error::other(format!("{} is a symlink; refusing a write that would leave the cut", part.display())),
                });
            }
        }
        if part.file_name().is_some_and(|n| n == "review") {
            break;
        }
        dir = part.parent();
    }
    Ok(())
}

/// Append one JSON line and fsync the file. Creates the parent directory if needed.
pub fn append_jsonl<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    refuse_symlinked_review_ancestors(path)?;
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(ReviewError::Write {
            path: path.to_path_buf(),
            source: std::io::Error::other(format!("{} is a symlink; an append would follow it outside the cut", path.display())),
        });
    }
    let mut line = serde_json::to_vec(value).map_err(|source| ReviewError::Json { path: path.to_path_buf(), source })?;
    line.push(b'\n');
    let parent = path.parent().ok_or_else(|| ReviewError::Write { path: path.to_path_buf(), source: std::io::Error::other("file has no parent directory") })?;
    std::fs::create_dir_all(parent).map_err(|source| ReviewError::Write { path: parent.to_path_buf(), source })?;
    let mut file =
        std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|source| ReviewError::Write { path: path.to_path_buf(), source })?;
    file.write_all(&line).map_err(|source| ReviewError::Write { path: path.to_path_buf(), source })?;
    file.sync_all().map_err(|source| ReviewError::Write { path: path.to_path_buf(), source })
}

/// Read a file, refusing to read more than `max_bytes`. `Ok(None)` when it is absent.
pub fn read_bounded(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(ReviewError::Read { path: path.to_path_buf(), source }),
    };
    let len = file.metadata().map_err(|source| ReviewError::Read { path: path.to_path_buf(), source })?.len();
    if len > max_bytes {
        return Err(ReviewError::Read {
            path: path.to_path_buf(),
            source: std::io::Error::other(format!("file is {len} bytes, over the {max_bytes} byte limit")),
        });
    }
    // +1 so an oversized file that grew between metadata and read is still caught.
    let cap = usize::try_from(len).unwrap_or(usize::MAX).saturating_add(1);
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1)).read_to_end(&mut buf).map_err(|source| ReviewError::Read { path: path.to_path_buf(), source })?;
    if buf.len() > cap.saturating_sub(1) {
        return Err(ReviewError::Read {
            path: path.to_path_buf(),
            source: std::io::Error::other(format!("file grew past the {max_bytes} byte limit while reading")),
        });
    }
    Ok(Some(buf))
}

/// Atomic write: temp file in the same directory, fsync, rename. The temp is cleaned up on failure.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    refuse_symlinked_review_ancestors(path)?;
    let parent = path.parent().ok_or_else(|| ReviewError::Write { path: path.to_path_buf(), source: std::io::Error::other("file has no parent directory") })?;
    std::fs::create_dir_all(parent).map_err(|source| ReviewError::Write { path: parent.to_path_buf(), source })?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = parent.join(format!(".{name}.tmp-{}-{}", std::process::id(), unique_suffix()));
    let outcome = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        sync_dir(parent);
        Ok(())
    })();
    match outcome {
        Ok(()) => Ok(()),
        Err(source) => {
            let _ = std::fs::remove_file(&tmp);
            Err(ReviewError::Write { path: path.to_path_buf(), source })
        }
    }
}

fn sync_dir(dir: &Path) {
    // Best-effort: directory fsync is not available on every platform/filesystem.
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

fn unique_suffix() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

/// Civil UTC date for a millisecond timestamp (proleptic Gregorian). Used for history file names,
/// so it must match Warnwatch's `chrono::Utc::format("%Y%m%d")`.
#[must_use]
pub fn ymd_utc(ms: i64) -> (i32, u32, u32) {
    let days = ms.div_euclid(86_400_000);
    civil_from_days(days)
}

// Howard Hinnant's civil_from_days, adapted to i64.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + i64::from(m <= 2);
    // year is within i32 range for any ms i64 can hold.
    let year_i32 = i32::try_from(year).unwrap_or(if year < 0 { i32::MIN } else { i32::MAX });
    (year_i32, m, d)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        p.push(format!("afif-review-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn ymd_utc_matches_known_dates() {
        assert_eq!(ymd_utc(0), (1970, 1, 1));
        assert_eq!(ymd_utc(1_788_000_000_000), (2026, 8, 29)); // 2026-08-29T..Z
        assert_eq!(ops_file_name(1_788_000_000_000), "ops-20260829.jsonl");
        // day boundary
        assert_eq!(ymd_utc(86_400_000 - 1), (1970, 1, 1));
        assert_eq!(ymd_utc(86_400_000), (1970, 1, 2));
        // before epoch
        assert_eq!(ymd_utc(-1), (1969, 12, 31));
    }

    #[test]
    fn atomic_write_leaves_no_temp_and_is_readable() {
        let dir = temp_dir("atomic");
        let path = dir.join("review/annotations.json");
        write_json(&path, &serde_json::json!({"a": 1})).unwrap();
        let v: serde_json::Value = read_json(&path, MAX_REVIEW_BYTES).unwrap().unwrap();
        assert_eq!(v["a"], 1);
        let names: Vec<String> = fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["annotations.json".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_history_file_is_refused_without_touching_its_target() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("history-link");
        let outside = dir.join("outside.jsonl");
        fs::write(&outside, b"original\n").unwrap();
        let ops = dir.join("review/history/ops-20261201.jsonl");
        fs::create_dir_all(ops.parent().unwrap()).unwrap();
        symlink(&outside, &ops).unwrap();
        let err = append_jsonl(&ops, &serde_json::json!({"op": "create"})).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert_eq!(fs::read(&outside).unwrap(), b"original\n", "the target outside the cut was untouched");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_review_directory_refuses_every_write() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("review-link");
        let outside = dir.join("outside-review");
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, dir.join("review")).unwrap();
        let ann = dir.join("review/annotations.json");
        let err = write_json(&ann, &serde_json::json!({"a": 1})).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        let ops = dir.join("review/history/ops-20261201.jsonl");
        let err = append_jsonl(&ops, &serde_json::json!({"op": "create"})).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert!(!outside.join("annotations.json").exists(), "the canonical target was untouched");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_annotations_file_is_replaced_and_its_target_is_untouched() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("annotations-link");
        let outside = dir.join("outside.json");
        fs::write(&outside, b"original").unwrap();
        let ann = dir.join("review/annotations.json");
        fs::create_dir_all(ann.parent().unwrap()).unwrap();
        symlink(&outside, &ann).unwrap();
        write_json(&ann, &serde_json::json!({"a": 1})).unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"original", "the link's target was untouched");
        assert!(fs::symlink_metadata(&ann).unwrap().file_type().is_file(), "the link was replaced by a regular file");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bounded_read_refuses_oversized_and_missing_is_none() {
        let dir = temp_dir("bounded");
        let path = dir.join("big.json");
        fs::write(&path, vec![b' '; 64]).unwrap();
        let err = read_bounded(&path, 16).unwrap_err();
        assert!(err.to_string().contains("over the 16 byte limit"), "{err}");
        assert!(read_bounded(&dir.join("missing.json"), 16).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_jsonl_creates_parent_and_adds_lines() {
        let dir = temp_dir("jsonl");
        let path = dir.join("history/ops-20260101.jsonl");
        append_jsonl(&path, &serde_json::json!({"op":"create","ms":1})).unwrap();
        append_jsonl(&path, &serde_json::json!({"op":"undo","ms":2})).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\"create\""));
        assert!(lines[1].contains("\"undo\""));
        let _ = fs::remove_dir_all(&dir);
    }
}
