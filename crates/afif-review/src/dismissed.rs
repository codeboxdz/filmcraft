//! Dismissed hit suggestions (`review/dismissed_hits.json`).

use std::path::Path;

use afif_model::dismissed::{DISMISSED_FORMAT, DismissedFile, DismissedHit};

use crate::disk::{MAX_REVIEW_BYTES, dismissed_path, read_json, write_json};
use crate::{Result, ReviewError};

/// Load dismissed hits, returning an empty file if missing.
pub fn load(cut_dir: &Path) -> Result<DismissedFile> {
    let path = dismissed_path(cut_dir);
    match read_json::<DismissedFile>(&path, MAX_REVIEW_BYTES)? {
        Some(file) => {
            if file.format != DISMISSED_FORMAT {
                return Err(ReviewError::UnsupportedFormat { path, found: file.format, expected: DISMISSED_FORMAT });
            }
            Ok(file)
        }
        None => Ok(DismissedFile::new(Vec::new())),
    }
}

/// Save dismissed hits atomically.
pub fn save(cut_dir: &Path, file: &DismissedFile) -> Result<()> {
    write_json(&dismissed_path(cut_dir), file)
}

/// Mark a hit dismissed. Idempotent: returns false if it was already present.
pub fn dismiss(cut_dir: &Path, hit_ref: &str, source: &str, now_ms: i64) -> Result<bool> {
    let mut file = load(cut_dir)?;
    if file.dismissed.iter().any(|d| d.hit_ref == hit_ref) {
        return Ok(false);
    }
    file.dismissed.push(DismissedHit { hit_ref: hit_ref.to_string(), source: source.to_string(), dismissed_ms: now_ms, extra: Default::default() });
    save(cut_dir, &file)?;
    Ok(true)
}

/// Restore (undismiss) a hit. Returns true if it was present.
pub fn restore(cut_dir: &Path, hit_ref: &str) -> Result<bool> {
    let mut file = load(cut_dir)?;
    let before = file.dismissed.len();
    file.dismissed.retain(|d| d.hit_ref != hit_ref);
    let changed = file.dismissed.len() != before;
    if changed {
        save(cut_dir, &file)?;
    }
    Ok(changed)
}

/// Whether a hit ref is dismissed.
pub fn is_dismissed(cut_dir: &Path, hit_ref: &str) -> Result<bool> {
    let file = load(cut_dir)?;
    Ok(file.dismissed.iter().any(|d| d.hit_ref == hit_ref))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        p.push(format!("afif-review-dismissed-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn dismiss_restore_round_trip() {
        let dir = temp_dir("roundtrip");
        assert!(!is_dismissed(&dir, "hit:1").unwrap());
        assert!(dismiss(&dir, "hit:1", "audio", 10).unwrap());
        assert!(!dismiss(&dir, "hit:1", "audio", 11).unwrap());
        assert!(is_dismissed(&dir, "hit:1").unwrap());
        assert!(restore(&dir, "hit:1").unwrap());
        assert!(!restore(&dir, "hit:1").unwrap());
        assert!(!is_dismissed(&dir, "hit:1").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
