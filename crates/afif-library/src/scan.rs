//! Library scan: which folders are cuts, what each one holds, and which folders hold a video the
//! pipeline has not processed yet.
//!
//! Read-only. Rules ported from Warnwatch (`library.rs`, `jobs.rs`), with these differences, each
//! logged in `docs/decisions.md`: a cut is listed when it has `audio/derived/hits.json` *or* a
//! manifest (so a half-built cut shows its problems); the walk does not follow symlinked folders
//! and is bounded in depth and entries; file lists are sorted so results are deterministic.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::cut::{Derived, read_derived};
use crate::hits::HitsLayer;
use crate::util::{CutPath, MAX_FILE_BYTES, clip, file_label, read_bounded};

/// Deepest folder a cut is looked for (the root is depth 0). Same as Warnwatch.
const MAX_DEPTH: usize = 4;

/// Directory entries looked at in one scan before it stops and says so.
const MAX_VISITED: usize = 20_000;

/// Files looked at in one folder when searching for a video.
const MAX_FILES_PER_DIR: usize = 10_000;

/// Extensions the pipeline accepts as a cut's video (Warnwatch `jobs.rs`).
const VIDEO_EXTS: &[&str] = &["mkv", "mp4", "webm", "mov", "m4v", "avi"];

/// Folders that are the pipeline's own working folders, never offered as a new cut (Warnwatch `jobs.rs`).
const SCRATCH_DIRS: &[&str] = &[
    "frames",
    "fc",
    "dm",
    "merged",
    "novad-turbo",
    "runs",
    "audio",
    "review",
    "derived",
    "wordlists",
    "docs",
    "backups",
    "tmp",
    "temp",
    "spk",
    "scripts",
    "target",
    "node_modules",
    "__pycache__",
    "venv",
    ".venv",
];

/// Whether a cut's derived files may be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum DerivedState {
    /// No derived files at all.
    Absent,
    /// Derived files exist but the manifest gate failed, or a file in the set did not parse. The
    /// strings say why; no machine data is shown for the cut.
    Incomplete(Vec<String>),
    /// The manifest verifies and every file in the set parsed.
    Verified,
}

/// One processed (or half-processed) cut.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CutSummary {
    /// The folder name.
    pub id: String,
    pub path: CutPath,
    pub language: Option<String>,
    pub video: Option<CutPath>,
    /// Why `video` is `None` when a video file *is* there: a symlink (the "link" ingest policy) whose
    /// target is gone (source moved, drive not mounted). `None` when there is simply no video.
    pub video_problem: Option<String>,
    pub derived: DerivedState,
    pub hits_count: usize,
    pub events_count: usize,
    pub has_quality: bool,
    /// The word list was modified after `hits.json` was written.
    pub stale: bool,
    pub wordlist_stamp: Option<String>,
    pub subtitle_stamp: Option<String>,
}

/// A folder with a video the pipeline has not processed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PendingCut {
    pub id: String,
    pub path: CutPath,
    pub video: Option<CutPath>,
    /// From `audio/cut.json` if present, else from the file name (`.en.`, ` - fr - `).
    pub language: Option<String>,
    /// A `.srt` sitting in the folder, the subtitle to register.
    pub srt_hint: Option<CutPath>,
}

/// The result of scanning a library folder.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct LibraryScan {
    pub root: CutPath,
    /// Sorted by id.
    pub cuts: Vec<CutSummary>,
    /// Sorted by id.
    pub pending: Vec<PendingCut>,
    /// Why part of the scan is missing (folder absent, too many entries).
    pub problems: Vec<String>,
}

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| exts.contains(&e.to_ascii_lowercase().as_str()))
}

/// Regular files directly in `dir`, sorted by name, at most `MAX_FILES_PER_DIR`.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    // `is_file` follows symlinks on purpose: the "link" ingest policy makes the video a symlink.
    let mut files: Vec<PathBuf> = entries.flatten().take(MAX_FILES_PER_DIR).map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    files
}

/// The cut's video: `video`, `video.mkv`, `video.mp4`, `video.webm`, else the first video file by name.
#[must_use]
pub fn find_video(dir: &Path) -> Option<CutPath> {
    for name in ["video", "video.mkv", "video.mp4", "video.webm"] {
        let p = dir.join(name);
        if p.is_file() {
            return Some(CutPath::new(p));
        }
    }
    files_in(dir).into_iter().find(|p| has_ext(p, VIDEO_EXTS)).map(CutPath::new)
}

/// A video-looking symlink in `dir` whose target does not exist, named in a sentence. File name only, never the target path.
fn broken_video_link(dir: &Path) -> Option<String> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut links: Vec<PathBuf> = entries
        .flatten()
        .take(MAX_FILES_PER_DIR)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_symlink()))
        .map(|e| e.path())
        .filter(|p| has_ext(p, VIDEO_EXTS) && !p.exists())
        .collect();
    links.sort();
    links.first().map(|p| format!("the video link {} points to a file that is missing (moved, or its drive is not mounted)", file_label(p)))
}

/// A folder is a cut when it has derived hits or a derived manifest.
#[must_use]
pub fn is_cut_dir(dir: &Path) -> bool {
    dir.join("audio/derived/hits.json").exists() || dir.join("audio/derived/manifest.json").exists()
}

fn is_stale(cut: &Path, hits: &HitsLayer) -> bool {
    let Some(wordlist) = hits.wordlist_file.as_deref() else { return false };
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    matches!((modified(&cut.join("audio/derived/hits.json")), modified(Path::new(wordlist))), (Some(hits_at), Some(list_at)) if list_at > hits_at)
}

pub(crate) fn summarize(cut: &Path, d: &Derived) -> CutSummary {
    let video = find_video(cut);
    let video_problem = if video.is_none() { broken_video_link(cut) } else { None };
    CutSummary {
        id: file_label(cut),
        path: CutPath::new(cut.to_path_buf()),
        language: d.lang.clone(),
        video,
        video_problem,
        derived: d.state.clone(),
        hits_count: d.hits.as_ref().map_or(0, |h| h.groups.len()),
        events_count: d.events.as_ref().map_or(0, |e| e.events.len()),
        has_quality: d.quality.is_some(),
        stale: d.hits.as_ref().is_some_and(|h| is_stale(cut, h)),
        wordlist_stamp: d.hits.as_ref().and_then(|h| h.wordlist.clone()),
        subtitle_stamp: d.hits.as_ref().and_then(|h| h.subtitle.clone()),
    }
}

/// Summary of one cut folder (reads and verifies its derived files).
#[must_use]
pub fn summarize_cut(cut: &Path) -> CutSummary {
    let (derived, _problems) = read_derived(cut);
    summarize(cut, &derived)
}

fn skip_name(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules" || name == "target"
}

/// Cut folders under `dir`. Symlinked folders are not followed (a loop cannot hang the scan).
fn collect_cut_dirs(dir: &Path, depth: usize, visited: &mut usize, out: &mut Vec<PathBuf>) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    if is_cut_dir(dir) {
        out.push(dir.to_path_buf());
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return true };
    for e in entries.flatten() {
        *visited += 1;
        if *visited > MAX_VISITED {
            return false;
        }
        if !e.file_type().is_ok_and(|t| t.is_dir()) || skip_name(&e.file_name().to_string_lossy()) {
            continue;
        }
        if !collect_cut_dirs(&e.path(), depth + 1, visited, out) {
            return false;
        }
    }
    true
}

fn image_count(dir: &Path) -> usize {
    files_in(dir).iter().filter(|p| has_ext(p, &["jpg", "jpeg", "png", "webp", "bmp"])).count()
}

fn srt_in(dir: &Path) -> Option<CutPath> {
    files_in(dir).into_iter().find(|p| has_ext(p, &["srt"])).map(CutPath::new)
}

fn language_hint(dir: &Path, video: &Path) -> Option<String> {
    let from_cut_json = read_bounded(&dir.join("audio/cut.json"), MAX_FILE_BYTES)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("language").and_then(Value::as_str).map(clip));
    if from_cut_json.is_some() {
        return from_cut_json;
    }
    let name = video.file_name()?.to_string_lossy().to_lowercase();
    if name.contains(" - en -") || name.contains(".en.") {
        Some("en".into())
    } else if name.contains(" - fr -") || name.contains(".fr.") {
        Some("fr".into())
    } else {
        None
    }
}

/// Folders directly under `root` that hold a video but are not cuts yet (Warnwatch `pending_cuts`).
fn pending_cuts(root: &Path) -> Vec<PendingCut> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = entries.flatten().take(MAX_VISITED).filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    dirs.sort();
    let mut out = Vec::new();
    for d in dirs {
        let name = file_label(&d);
        if is_cut_dir(&d) || name.starts_with('.') || SCRATCH_DIRS.contains(&name.as_str()) || image_count(&d) >= 3 {
            continue;
        }
        let Some(video) = find_video(&d) else { continue };
        out.push(PendingCut { id: name, language: language_hint(&d, video.as_path()), srt_hint: srt_in(&d), video: Some(video), path: CutPath::new(d) });
    }
    out
}

/// Scans a library folder: every cut (with the manifest gate applied to each) and every pending video.
/// Never fails; whatever could not be scanned is named in [`LibraryScan::problems`].
#[must_use]
pub fn scan_library(root: &Path) -> LibraryScan {
    let mut problems = Vec::new();
    if !root.is_dir() {
        problems.push(format!("the library folder {} does not exist", root.display()));
        return LibraryScan { root: CutPath::new(root.to_path_buf()), cuts: Vec::new(), pending: Vec::new(), problems };
    }
    let mut dirs = Vec::new();
    let mut visited = 0;
    if !collect_cut_dirs(root, 0, &mut visited, &mut dirs) {
        problems.push(format!("the scan stopped after {MAX_VISITED} entries; some folders were not looked at"));
    }
    let mut cuts: Vec<CutSummary> = dirs.iter().map(|d| summarize_cut(d)).collect();
    cuts.sort_by(|a, b| a.id.cmp(&b.id));
    let mut pending = pending_cuts(root);
    pending.sort_by(|a, b| a.id.cmp(&b.id));
    LibraryScan { root: CutPath::new(root.to_path_buf()), cuts, pending, problems }
}

#[cfg(test)]
mod tests {
    use super::{DerivedState, find_video, scan_library, summarize_cut};
    use crate::testutil::{TempDir, fixture, write, write_with_manifest};

    /// A cut built the way the pipeline builds one: hits and events listed in a manifest that verifies.
    fn build_cut(root: &std::path::Path, name: &str, hits: &str, events: &str) {
        let derived = root.join(name).join("audio/derived");
        write_with_manifest(&derived, "manifest.json", &[("hits.json", hits), ("language_events.json", events)]);
    }

    #[test]
    fn a_verified_cut_is_listed_with_its_counts() {
        let lib = TempDir::new("scan-ok");
        build_cut(&lib.path, "ep-en", &fixture("en-hits.json"), &fixture("en-events.json"));
        let scan = scan_library(&lib.path);
        let cut = scan.cuts.first().expect("one cut");
        assert_eq!(cut.id, "ep-en");
        assert_eq!(cut.derived, DerivedState::Verified);
        assert_eq!(cut.language.as_deref(), Some("en"));
        assert_eq!(cut.hits_count, fixture("en-hits.json").matches("\"id\": \"hit_").count());
        assert_eq!(cut.events_count, fixture("en-events.json").matches("\"topic\":").count());
        assert!(!cut.has_quality && !cut.stale);
        assert!(scan.problems.is_empty() && scan.pending.is_empty());
    }

    #[test]
    fn a_cut_that_fails_the_gate_is_listed_with_no_machine_data() {
        let lib = TempDir::new("scan-gate");
        build_cut(&lib.path, "ep-fr", &fixture("fr-hits.json"), &fixture("fr-events.json"));
        // the file changes after the manifest was written
        write(&lib.path, "ep-fr/audio/derived/hits.json", &fixture("en-hits.json"));
        let cut = scan_library(&lib.path).cuts.into_iter().next().expect("listed");
        assert!(matches!(&cut.derived, DerivedState::Incomplete(p) if p.iter().any(|m| m.contains("content differs"))), "{:?}", cut.derived);
        assert_eq!((cut.hits_count, cut.events_count, cut.language), (0, 0, None));
    }

    #[test]
    fn hits_without_a_manifest_are_not_read() {
        let lib = TempDir::new("scan-nomanifest");
        write(&lib.path, "old/audio/derived/hits.json", &fixture("en-hits.json"));
        let cut = scan_library(&lib.path).cuts.into_iter().next().expect("listed");
        assert!(matches!(&cut.derived, DerivedState::Incomplete(p) if p.iter().any(|m| m.contains("manifest.json is missing"))), "{:?}", cut.derived);
        assert_eq!(cut.hits_count, 0);
    }

    #[test]
    fn a_video_folder_without_derived_files_is_pending() {
        let lib = TempDir::new("scan-pending");
        write(&lib.path, "new-ep/Show - S01E01 - en - cut.mkv", "x");
        write(&lib.path, "new-ep/Show.S01E01.en.srt", "1");
        write(&lib.path, "frames/a.mkv", "x");
        write(&lib.path, "dump/a.png", "x");
        write(&lib.path, "dump/b.png", "x");
        write(&lib.path, "dump/c.png", "x");
        write(&lib.path, "dump/v.mkv", "x");
        let scan = scan_library(&lib.path);
        let ids: Vec<&str> = scan.pending.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["new-ep"], "scratch and image-dump folders are not offered");
        let p = scan.pending.first().expect("pending");
        assert_eq!(p.language.as_deref(), Some("en"));
        assert!(p.srt_hint.is_some() && p.video.is_some());
    }

    #[test]
    fn a_missing_library_folder_is_a_problem_not_a_panic() {
        let lib = TempDir::new("scan-missing");
        let scan = scan_library(&lib.path.join("nope"));
        assert!(scan.cuts.is_empty() && scan.problems.len() == 1);
    }

    #[test]
    fn find_video_prefers_the_plain_names_then_sorts() {
        let dir = TempDir::new("scan-video");
        write(&dir.path, "b.mkv", "x");
        write(&dir.path, "a.mp4", "x");
        assert_eq!(find_video(&dir.path).map(|p| p.display_string()).and_then(|s| s.rsplit('/').next().map(str::to_string)), Some("a.mp4".to_string()));
        write(&dir.path, "video.mkv", "x");
        assert!(find_video(&dir.path).is_some_and(|p| p.display_string().ends_with("video.mkv")));
    }

    /// The real FR S01E04 cut: its .mkv is a symlink whose target is gone. The scan said `video: null` and nothing else.
    #[cfg(unix)]
    #[test]
    fn a_dangling_video_link_is_named_not_silently_missing() {
        let dir = TempDir::new("scan-dangling");
        std::os::unix::fs::symlink(dir.path.join("gone.mkv"), dir.path.join("Show - S01E04.mkv")).expect("symlink");
        assert!(find_video(&dir.path).is_none());
        let s = summarize_cut(&dir.path);
        assert!(s.video.is_none());
        let problem = s.video_problem.unwrap_or_default();
        assert!(problem.contains("Show - S01E04.mkv") && problem.contains("missing"), "{problem}");
        assert!(!problem.contains("gone.mkv"), "the target path is not revealed");
        // a folder with no video at all has no problem to report
        let empty = TempDir::new("scan-novideo");
        assert!(summarize_cut(&empty.path).video_problem.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_loop_does_not_hang_the_scan() {
        let lib = TempDir::new("scan-loop");
        write(&lib.path, "a/x.txt", "x");
        std::os::unix::fs::symlink(&lib.path, lib.path.join("a/back")).expect("symlink");
        let scan = scan_library(&lib.path);
        assert!(scan.cuts.is_empty());
    }
}
