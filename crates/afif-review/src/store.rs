//! Annotation store: load/save `review/annotations.json`, apply patches, keep history.
//!
//! This is the L2 write path. It never touches `audio/**`. Writes are atomic and history is
//! append-only. The store holds the in-memory annotations file for one cut; callers persist it
//! through the methods here.

use std::path::{Path, PathBuf};

use afif_model::annotations::{ANNOTATIONS_FORMAT, Annotation, AnnotationsFile, DEFAULT_AUTHOR, State};
use afif_model::history::HistoryOp;

use crate::disk::{MAX_REVIEW_BYTES, annotations_path, read_json, write_json};
use crate::history::{append_change, history_status, redo as history_redo, undo as history_undo};
use crate::patch::{self, AnnotationPatch, WriteOutcome};
use crate::{Result, ReviewError};

/// Loaded annotation store for one cut.
#[derive(Clone, Debug)]
pub struct AnnotationStore {
    cut_dir: PathBuf,
    file: AnnotationsFile,
}

impl AnnotationStore {
    /// Load `review/annotations.json`, or create an empty file in memory if absent.
    pub fn load(cut_dir: &Path, now_ms: i64) -> Result<Self> {
        let path = annotations_path(cut_dir);
        let file = match read_json::<AnnotationsFile>(&path, MAX_REVIEW_BYTES)? {
            Some(file) => {
                if file.format != ANNOTATIONS_FORMAT {
                    return Err(ReviewError::UnsupportedFormat { path, found: file.format, expected: ANNOTATIONS_FORMAT });
                }
                file
            }
            None => {
                let cut = cut_dir.file_name().and_then(|n| n.to_str()).unwrap_or("cut").to_string();
                AnnotationsFile::empty(&cut, now_ms)
            }
        };
        Ok(Self { cut_dir: cut_dir.to_path_buf(), file })
    }

    /// The in-memory annotations file.
    #[must_use]
    pub fn file(&self) -> &AnnotationsFile {
        &self.file
    }

    /// Mutable access for callers that need to run validation/read-only inspection. Prefer write
    /// methods for mutations so history stays correct.
    pub fn file_mut(&mut self) -> &mut AnnotationsFile {
        &mut self.file
    }

    /// Replace the in-memory file. Intended for undo/redo replay; does not write to disk.
    pub fn set_file(&mut self, file: AnnotationsFile) {
        self.file = file;
    }

    /// The cut directory.
    #[must_use]
    pub fn cut_dir(&self) -> &Path {
        &self.cut_dir
    }

    /// Persist the current file atomically.
    pub fn save(&self) -> Result<()> {
        write_json(&annotations_path(&self.cut_dir), &self.file)
    }

    /// Create an annotation, save, and append a history create line.
    pub fn create(&mut self, patch: &AnnotationPatch, id: String, now_ms: i64) -> Result<WriteOutcome> {
        let outcome = patch::create(&mut self.file, patch, id, now_ms)?;
        self.save()?;
        if let Some(after) = &outcome.after {
            append_change(&self.cut_dir, HistoryOp::Create, &after.id, None, Some(after), now_ms)?;
        }
        Ok(outcome)
    }

    /// Update an annotation, save, and append a history update line.
    pub fn update(&mut self, id: &str, patch: &AnnotationPatch, now_ms: i64) -> Result<WriteOutcome> {
        let outcome = patch::update(&mut self.file, id, patch, now_ms)?;
        self.save()?;
        append_change(&self.cut_dir, HistoryOp::Update, id, outcome.before.as_ref(), outcome.after.as_ref(), now_ms)?;
        Ok(outcome)
    }

    /// Delete an annotation, save, and append a history delete line.
    pub fn delete(&mut self, id: &str, now_ms: i64) -> Result<WriteOutcome> {
        let outcome = patch::delete(&mut self.file, id, now_ms)?;
        self.save()?;
        if let Some(before) = &outcome.before {
            append_change(&self.cut_dir, HistoryOp::Delete, &before.id, Some(before), None, now_ms)?;
        }
        Ok(outcome)
    }

    /// Set the workflow state as one history op. Validated and disputed records get the audit
    /// fields Warnwatch's `annotation_set_state` writes. Other states leave them alone.
    pub fn set_state(&mut self, id: &str, state: State, now_ms: i64) -> Result<WriteOutcome> {
        let idx = self.file.annotations.iter().position(|a| a.id == id).ok_or_else(|| ReviewError::Patch(crate::PatchError::NotFound(id.to_string())))?;
        let Some(before) = self.file.annotations.get(idx).cloned() else {
            return Err(ReviewError::Patch(crate::PatchError::NotFound(id.to_string())));
        };
        let mut after = before.clone();
        after.state = state.as_str().to_string();
        if matches!(state, State::Validated | State::Disputed) {
            after.reviewed_ms = Some(now_ms);
            after.reviewed_by = Some(DEFAULT_AUTHOR.to_string());
        }
        after.updated_ms = now_ms;
        self.file.annotations[idx] = after.clone();
        self.file.updated_ms = now_ms;
        self.save()?;
        append_change(&self.cut_dir, HistoryOp::Update, id, Some(&before), Some(&after), now_ms)?;
        Ok(WriteOutcome { before: Some(before), after: Some(after) })
    }

    /// Undo the newest undoable change.
    pub fn undo(&mut self, now_ms: i64) -> Result<crate::history::UndoOutcome> {
        let out = history_undo(&self.cut_dir, &mut self.file, now_ms)?;
        self.save()?;
        Ok(out)
    }

    /// Redo the newest redoable undo.
    pub fn redo(&mut self, now_ms: i64) -> Result<crate::history::RedoOutcome> {
        let out = history_redo(&self.cut_dir, &mut self.file, now_ms)?;
        self.save()?;
        Ok(out)
    }

    /// Number of history lines and whether undo is currently possible.
    pub fn history_status(&self) -> Result<(usize, bool)> {
        history_status(&self.cut_dir)
    }

    /// Find an annotation by id.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Annotation> {
        self.file.annotations.iter().find(|a| a.id == id)
    }
}

/// Generate an annotation id in Warnwatch's style: `ann_<ms>_<rand4hex>`.
#[must_use]
pub fn new_annotation_id(now_ms: i64) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    format!("ann_{now_ms}_{nanos:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        p.push(format!("afif-review-store-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn patch() -> AnnotationPatch {
        AnnotationPatch { span_ms: Some([100, 200]), slug: Some("language.profanity".to_string()), tier: Some(1), ..AnnotationPatch::default() }
    }

    #[test]
    fn create_update_delete_undo_redo_persist() {
        let dir = temp_dir("crud");
        let mut store = AnnotationStore::load(&dir, 0).unwrap();
        let id = "ann_1".to_string();
        store.create(&patch(), id.clone(), 10).unwrap();
        assert_eq!(store.file().annotations.len(), 1);
        let p2 = AnnotationPatch { span_ms: Some([120, 220]), ..AnnotationPatch::default() };
        store.update(&id, &p2, 20).unwrap();
        assert_eq!(store.file().annotations[0].span_ms, [120, 220]);
        store.delete(&id, 30).unwrap();
        assert!(store.file().annotations.is_empty());

        store.undo(40).unwrap(); // undo delete
        assert_eq!(store.file().annotations.len(), 1);
        store.undo(50).unwrap(); // undo update
        assert_eq!(store.file().annotations[0].span_ms, [100, 200]);
        store.undo(60).unwrap(); // undo create
        assert!(store.file().annotations.is_empty());
        store.redo(70).unwrap(); // redo create
        assert_eq!(store.file().annotations.len(), 1);

        // reload from disk
        let store2 = AnnotationStore::load(&dir, 80).unwrap();
        assert_eq!(store2.file().annotations.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
