//! Append-only history log (`review/history/ops-YYYYMMDD.jsonl`) and undo/redo.
//!
//! Format is Warnwatch-compatible: one JSON object per line with `ms`, `op`, `id`, `before`,
//! `after`, and optional `undoOf` / `redoOf`. Undo appends an `undo` line referencing the change
//! it reverses. Redo appends an ordinary change line (`create`/`update`/`delete`) with `redoOf`
//! pointing at the undo line it re-applies (D19: Warnwatch treats unknown fields as ignorable, so
//! this stays compatible).

use std::path::{Path, PathBuf};

use afif_model::annotations::{Annotation, AnnotationsFile};
use afif_model::history::{HistoryLine, HistoryOp, format_line_ref, parse_line_ref};

use crate::disk::{append_jsonl, history_dir, ops_file_name, read_bounded};
use crate::{HistoryError, Result, ReviewError};

/// Maximum size of one ops file read for undo/redo scanning (8 MiB).
const MAX_HISTORY_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Append one change line to today's ops file. Returns the reference `<file>:<line>`.
pub fn append_change(cut_dir: &Path, op: HistoryOp, id: &str, before: Option<&Annotation>, after: Option<&Annotation>, now_ms: i64) -> Result<String> {
    append_change_with_redo(cut_dir, op, id, before, after, now_ms, None)
}

/// Append a change line that is a redo of an undo line.
pub fn append_redo_change(
    cut_dir: &Path,
    op: HistoryOp,
    id: &str,
    before: Option<&Annotation>,
    after: Option<&Annotation>,
    now_ms: i64,
    redo_of: &str,
) -> Result<String> {
    append_change_with_redo(cut_dir, op, id, before, after, now_ms, Some(redo_of.to_string()))
}

fn append_change_with_redo(
    cut_dir: &Path,
    op: HistoryOp,
    id: &str,
    before: Option<&Annotation>,
    after: Option<&Annotation>,
    now_ms: i64,
    redo_of: Option<String>,
) -> Result<String> {
    debug_assert!(op.is_change(), "append_change requires create/update/delete");
    let file_name = ops_file_name(now_ms);
    let path = history_dir(cut_dir).join(&file_name);
    let line = HistoryLine {
        ms: now_ms,
        op,
        id: id.to_string(),
        before: before.map(annotation_to_value),
        after: after.map(annotation_to_value),
        undo_of: None,
        redo_of,
    };
    append_jsonl(&path, &line)?;
    let line_no = count_lines(&path)?;
    Ok(format_line_ref(&file_name, line_no))
}

/// Append an undo marker line. Returns the reference `<file>:<line>` of the undo line.
pub fn append_undo(cut_dir: &Path, undone_ref: &str, now_ms: i64) -> Result<String> {
    let file_name = ops_file_name(now_ms);
    let path = history_dir(cut_dir).join(&file_name);
    let id = format!("undo_{undone_ref}");
    let line = HistoryLine { ms: now_ms, op: HistoryOp::Undo, id, before: None, after: None, undo_of: Some(undone_ref.to_string()), redo_of: None };
    append_jsonl(&path, &line)?;
    let line_no = count_lines(&path)?;
    Ok(format_line_ref(&file_name, line_no))
}

/// The newest change that can be undone, or `None`.
pub fn last_undoable(cut_dir: &Path) -> Result<Option<UndoTarget>> {
    let entries = scan_history(cut_dir)?;
    Ok(find_last_undoable(&entries))
}

/// The newest undo that can be redone, or `None`.
pub fn last_redoable(cut_dir: &Path) -> Result<Option<RedoTarget>> {
    let entries = scan_history(cut_dir)?;
    Ok(find_last_redoable(&entries))
}

/// Apply an undo to `file` and append the undo marker. Returns what changed.
pub fn undo(cut_dir: &Path, file: &mut AnnotationsFile, now_ms: i64) -> Result<UndoOutcome> {
    let entries = scan_history(cut_dir)?;
    let target = find_last_undoable(&entries).ok_or_else(|| HistoryError::Conflict("nothing to undo".to_string()))?;
    let inverse = inverse_for_undo(&target)?;
    apply_change(file, &inverse)?;
    file.updated_ms = now_ms;
    let undo_ref = append_undo(cut_dir, &target.reference, now_ms)?;
    Ok(UndoOutcome { undone: target.reference, undo_ref, applied: inverse })
}

/// Apply a redo to `file` and append a redo change line. Returns what changed.
pub fn redo(cut_dir: &Path, file: &mut AnnotationsFile, now_ms: i64) -> Result<RedoOutcome> {
    let entries = scan_history(cut_dir)?;
    let target = find_last_redoable(&entries).ok_or_else(|| HistoryError::Conflict("nothing to redo".to_string()))?;
    let change = change_for_redo(&target)?;
    apply_change(file, &change)?;
    file.updated_ms = now_ms;
    let redo_ref = append_redo_change(cut_dir, change.op, &change.id, change.before.as_ref(), change.after.as_ref(), now_ms, &target.undo_ref)?;
    Ok(RedoOutcome { redone_undo: target.undo_ref, redo_ref, applied: change })
}

/// A resolved undo target.
#[derive(Clone, Debug)]
pub struct UndoTarget {
    pub reference: String,
    pub op: HistoryOp,
    pub id: String,
    pub before: Option<Annotation>,
    pub after: Option<Annotation>,
}

/// A resolved redo target.
#[derive(Clone, Debug)]
pub struct RedoTarget {
    pub undo_ref: String,
    pub undone: UndoTarget,
}

/// A change to apply to the annotation file.
#[derive(Clone, Debug)]
pub struct AppliedChange {
    pub op: HistoryOp,
    pub id: String,
    pub before: Option<Annotation>,
    pub after: Option<Annotation>,
}

/// Result of an undo.
#[derive(Clone, Debug)]
pub struct UndoOutcome {
    pub undone: String,
    pub undo_ref: String,
    pub applied: AppliedChange,
}

/// Result of a redo.
#[derive(Clone, Debug)]
pub struct RedoOutcome {
    pub redone_undo: String,
    pub redo_ref: String,
    pub applied: AppliedChange,
}

#[derive(Clone, Debug)]
struct Entry {
    file_name: String,
    line_no: usize,
    line: HistoryLine,
}

fn scan_history(cut_dir: &Path) -> Result<Vec<Entry>> {
    let dir = history_dir(cut_dir);
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(ReviewError::Read { path: dir, source }),
    };
    let mut files: Vec<PathBuf> = Vec::new();
    for e in rd {
        let e = e.map_err(|source| ReviewError::Read { path: dir.clone(), source })?;
        let p = e.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with("ops-") && name.ends_with(".jsonl") {
            files.push(p);
        }
    }
    files.sort();
    let mut out = Vec::new();
    for p in files {
        let Some(name) = p.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        let Some(bytes) = read_bounded(&p, MAX_HISTORY_FILE_BYTES)? else { continue };
        let text = String::from_utf8_lossy(&bytes);
        for (i, raw) in text.lines().enumerate() {
            if raw.trim().is_empty() {
                continue;
            }
            let line_no = i.saturating_add(1);
            let Ok(line) = serde_json::from_str::<HistoryLine>(raw) else {
                // Hostile/corrupt line: skip it, don't kill history.
                continue;
            };
            out.push(Entry { file_name: name.clone(), line_no, line });
        }
    }
    Ok(out)
}

fn find_last_undoable(entries: &[Entry]) -> Option<UndoTarget> {
    let mut undone: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut redone_undos: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for e in entries {
        if e.line.op == HistoryOp::Undo {
            if let Some(r) = &e.line.undo_of {
                undone.insert(r.clone());
                // If this undo was later redone, clear that mark; handled by redo_of below.
                redone_undos.remove(&format_line_ref(&e.file_name, e.line_no));
            }
        } else if e.line.op.is_change()
            && let Some(redo_of) = &e.line.redo_of
        {
            // A redo re-applies the target of that undo; mark undo as no-longer-effective for redo,
            // and mark the original change as not undone.
            redone_undos.insert(redo_of.clone());
            if let Some((undo_file, undo_line)) = parse_line_ref(redo_of)
                && let Some(undone_ref) = undo_target_ref(entries, undo_file, undo_line)
            {
                undone.remove(&undone_ref);
            }
        }
    }
    for e in entries.iter().rev() {
        if !e.line.op.is_change() {
            continue;
        }
        // A redo line is an ordinary change; it can be undone like any other change.
        let reference = format_line_ref(&e.file_name, e.line_no);
        if undone.contains(&reference) {
            continue;
        }
        return Some(UndoTarget { reference, op: e.line.op, id: e.line.id.clone(), before: e.line.before_annotation(), after: e.line.after_annotation() });
    }
    None
}

fn find_last_redoable(entries: &[Entry]) -> Option<RedoTarget> {
    // An undo is redoable when it is the newest effective undo whose target is still undone,
    // and no later change has been appended after it except other undo/redo mechanics? Keep it
    // simple and Warnwatch-like: redo the newest undo line that has not been redone.
    let mut redone_undos: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut undone_refs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for e in entries {
        if e.line.op == HistoryOp::Undo {
            if let Some(r) = &e.line.undo_of {
                undone_refs.insert(r.clone());
            }
        } else if e.line.op.is_change() {
            if let Some(redo_of) = &e.line.redo_of {
                redone_undos.insert(redo_of.clone());
                if let Some((undo_file, undo_line)) = parse_line_ref(redo_of)
                    && let Some(undone_ref) = undo_target_ref(entries, undo_file, undo_line)
                {
                    undone_refs.remove(&undone_ref);
                }
            } else {
                // A plain new change after undos clears redo stack semantics, like normal editors.
                // We model this by ignoring older undos for redo once a new non-redo change appears.
                // Track by resetting redo candidates at the end.
            }
        }
    }

    // Find newest undo not redone, but only if no plain change happened after it.
    let mut latest_plain_change: Option<usize> = None;
    for (idx, e) in entries.iter().enumerate() {
        if e.line.op.is_change() && e.line.redo_of.is_none() {
            latest_plain_change = Some(idx);
        }
    }
    for (idx, e) in entries.iter().enumerate().rev() {
        if e.line.op != HistoryOp::Undo {
            continue;
        }
        if let Some(plain) = latest_plain_change
            && plain > idx
        {
            return None;
        }
        let undo_ref = format_line_ref(&e.file_name, e.line_no);
        if redone_undos.contains(&undo_ref) {
            continue;
        }
        let Some(target_ref) = e.line.undo_of.as_deref() else { continue };
        let Some((file, line_no)) = parse_line_ref(target_ref) else { continue };
        let Some(target) = resolve_change(entries, file, line_no) else { continue };
        // Target must still be undone.
        if !undone_refs.contains(target_ref) {
            continue;
        }
        return Some(RedoTarget { undo_ref, undone: target });
    }
    None
}

fn undo_target_ref(entries: &[Entry], undo_file: &str, undo_line: usize) -> Option<String> {
    entries.iter().find(|e| e.file_name == undo_file && e.line_no == undo_line).and_then(|e| e.line.undo_of.clone())
}

fn resolve_change(entries: &[Entry], file: &str, line_no: usize) -> Option<UndoTarget> {
    let e = entries.iter().find(|e| e.file_name == file && e.line_no == line_no)?;
    if !e.line.op.is_change() {
        return None;
    }
    Some(UndoTarget {
        reference: format_line_ref(&e.file_name, e.line_no),
        op: e.line.op,
        id: e.line.id.clone(),
        before: e.line.before_annotation(),
        after: e.line.after_annotation(),
    })
}

fn inverse_for_undo(target: &UndoTarget) -> std::result::Result<AppliedChange, HistoryError> {
    match target.op {
        HistoryOp::Create => Ok(AppliedChange { op: HistoryOp::Delete, id: target.id.clone(), before: target.after.clone(), after: None }),
        HistoryOp::Delete => Ok(AppliedChange { op: HistoryOp::Create, id: target.id.clone(), before: None, after: target.before.clone() }),
        HistoryOp::Update => Ok(AppliedChange { op: HistoryOp::Update, id: target.id.clone(), before: target.after.clone(), after: target.before.clone() }),
        HistoryOp::Undo | HistoryOp::Unknown => Err(HistoryError::NotAChange { file: target.reference.clone(), line: 0 }),
    }
}

fn change_for_redo(target: &RedoTarget) -> std::result::Result<AppliedChange, HistoryError> {
    let t = &target.undone;
    match t.op {
        HistoryOp::Create | HistoryOp::Update | HistoryOp::Delete => {
            Ok(AppliedChange { op: t.op, id: t.id.clone(), before: t.before.clone(), after: t.after.clone() })
        }
        HistoryOp::Undo | HistoryOp::Unknown => Err(HistoryError::NotAChange { file: t.reference.clone(), line: 0 }),
    }
}

fn apply_change(file: &mut AnnotationsFile, change: &AppliedChange) -> Result<()> {
    match change.op {
        HistoryOp::Create => {
            let Some(ann) = &change.after else {
                return Err(ReviewError::History(HistoryError::Conflict(format!("create {} has no after value", change.id))));
            };
            if let Some(idx) = file.annotations.iter().position(|a| a.id == ann.id) {
                if let Some(slot) = file.annotations.get_mut(idx) {
                    *slot = ann.clone();
                } else {
                    file.annotations.push(ann.clone());
                }
            } else {
                file.annotations.push(ann.clone());
            }
        }
        HistoryOp::Delete => {
            if let Some(idx) = file.annotations.iter().position(|a| a.id == change.id) {
                file.annotations.remove(idx);
            } else if change.before.is_some() {
                // already absent: tolerate idempotent replay
            } else {
                return Err(ReviewError::History(HistoryError::Conflict(format!("delete {} has no before value", change.id))));
            }
        }
        HistoryOp::Update => {
            let Some(after) = &change.after else {
                return Err(ReviewError::History(HistoryError::Conflict(format!("update {} has no after value", change.id))));
            };
            let Some(idx) = file.annotations.iter().position(|a| a.id == change.id) else {
                return Err(ReviewError::History(HistoryError::Conflict(format!("update {} target missing", change.id))));
            };
            let Some(slot) = file.annotations.get_mut(idx) else {
                return Err(ReviewError::History(HistoryError::Conflict(format!("update {} target missing", change.id))));
            };
            *slot = after.clone();
        }
        HistoryOp::Undo | HistoryOp::Unknown => {
            return Err(ReviewError::History(HistoryError::Conflict("cannot apply undo/unknown as change".to_string())));
        }
    }
    Ok(())
}

fn count_lines(path: &Path) -> Result<usize> {
    let Some(bytes) = read_bounded(path, MAX_HISTORY_FILE_BYTES)? else { return Ok(0) };
    Ok(String::from_utf8_lossy(&bytes).lines().filter(|l| !l.trim().is_empty()).count())
}

fn annotation_to_value(a: &Annotation) -> serde_json::Value {
    serde_json::to_value(a).unwrap_or(serde_json::Value::Null)
}

/// Count history entries and whether undo is available.
pub fn history_status(cut_dir: &Path) -> Result<(usize, bool)> {
    let entries = scan_history(cut_dir)?;
    let can_undo = find_last_undoable(&entries).is_some();
    Ok((entries.len(), can_undo))
}

#[cfg(test)]
mod tests {
    use afif_model::annotations::{Annotation, AnnotationsFile, State, TopicValue};

    use super::*;

    fn ann(id: &str, start: i64, end: i64) -> Annotation {
        Annotation {
            id: id.to_string(),
            cut: "en".to_string(),
            span_ms: [start, end],
            global: false,
            topic: TopicValue { slug: "language.profanity".to_string(), tier: 1, count: None },
            evidence: Vec::new(),
            evidence_changed: false,
            description: Default::default(),
            detail: Default::default(),
            counterpart: None,
            modality: "audio".to_string(),
            modality_override: false,
            state: State::Draft.as_str().to_string(),
            created_ms: 1,
            updated_ms: 1,
            reviewed_ms: None,
            created_by: "owner".to_string(),
            reviewed_by: None,
            tags: Vec::new(),
            extra: Default::default(),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        p.push(format!("afif-review-hist-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn undo_and_redo_round_trip() {
        let dir = temp_dir("roundtrip");
        let mut file = AnnotationsFile::empty("en", 0);
        let a = ann("ann_1", 100, 200);
        file.annotations.push(a.clone());
        append_change(&dir, HistoryOp::Create, "ann_1", None, Some(&a), 1_700_000_000_000).unwrap();
        let out = undo(&dir, &mut file, 1_700_000_000_001).unwrap();
        assert!(file.annotations.is_empty());
        assert!(out.undo_ref.contains(":"));
        let out2 = redo(&dir, &mut file, 1_700_000_000_002).unwrap();
        assert_eq!(file.annotations.len(), 1);
        assert_eq!(file.annotations[0].id, "ann_1");
        assert!(out2.applied.op.is_change());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
