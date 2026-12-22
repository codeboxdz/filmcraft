# Warncraft backlog

Items the owner has decided to leave for later. Not decisions; nothing here is scheduled.

## B1. Library root does not stay on the working copy (fixed 2026-12-03)

**Symptom.** The owner sets the Library root to `~/workspace/warncraft/work` (a writable copy of the real
S01E04 cut) and has to set it again on every launch. On a fresh launch the app lands on the real
library, `/home/sero/Documents/test-vision`, which is locked read-only (`chmod -R a-w`) after the
`review/` folder was lost on 2026-11-28. Writing there fails with `Permission denied (os error 13)`.

**Fix.** `LibraryState` is now saved to `<data dir>/library.json` the moment the root changes (the
Change… picker and `library.setRoot` both call `set_root`), and loaded in `FilmcraftApp::new`.
`WARNCRAFT_LIBRARY_ROOT` overrides the saved value and Warnwatch's `library_root`; the Library header
warns when `FILMCRAFT_AUTOMATION_WRITE_ROOT` (or `--automation-write-root`) excludes the effective
root. Round-trip test: `crates/ui-egui/src/panels/library.rs` (module `tests`).


## B2. Cause of the lost `review/` folder (investigated 2026-12-22)

`review/` disappeared from the real S01E04 cut on 2026-11-28; restored from a scratch copy, backup in
`~/backups/s01e04-review-2026-11-29`.

**Verdict: no code path in any of the three codebases deletes a cut's `review/` folder. The loss was
a manual copy/move slip by the owner that evening (confirmed 2026-12-22: the cut was being
moved/copied around 20:15, right after the pipeline run).** The write guard below remains as
defence in depth and is not implicated. Details: plan §37 in `docs/warncraft-plan.md`.

Evidence, in short:

- Timeline (all local time, from file timestamps): the pipeline run finished writing at 20:17:57
  (`pipeline.log`, `derived/*`, `status.json`, stage `audio.rebuild` 19:17:56Z–19:17:57Z). The cut
  dir's mtime equals that second — the deletion did **not** stamp it then, so it happened within
  ~20:18–20:20, after the run. Every other entry the run created (`audio/`, `frames/`, `vision/`,
  `runs/`) kept its mtime; only the pre-existing `review/` entry was removed. Programmatic
  rewrites of the whole cut would have restamped several entries.
- The unread code from the original note has now been read: `manifest.py` (only `invalidate()`
  unlinks one manifest file), `ids.py` (atomic save only), `locate.py`, `siglip_*.py`, plus
  Warnwatch's other Rust files. The only production recursive delete anywhere is `jobs.rs:301`
  (`video_add` cleanup of a folder it created seconds earlier, guarded by an existence check) —
  it cannot reach an existing cut. `afif-library` is read-only by design. `edit_cli.py`'s
  `rmtree`s all target its own run/output dirs.
- Nothing in bash history, the journal, or Trash from that window explains it; the restore commands
  (Nov 29) are the only ones recorded. That is consistent with a file-manager move or an
  unrecorded shell copy that evening.
