# Warncraft plan (Step 1: research only)

Warncraft is a local clone of FilmCraft (no upstream remote) that becomes the content-warning review app.
FilmCraft's own model and rules win everywhere (AGENTS.md, `docs/architecture.md`). This file says
where our additions go. It was written from the source in this clone on 2026-11-28; nothing was built.

## 0. What was and was not checked

Read in source: `AGENTS.md`, `docs/architecture.md`, root `Cargo.toml`, `xtask/src/main.rs`,
`crates/ui-egui/src/{dock,panels,menus,state,brand}.rs`, `panels/{misc,markers_panel}.rs`,
`crates/engine/src/commands.rs`, `docs/brand/LICENSE-brand.txt`, and the `Cargo.toml` and file lists of
`~/workspace/afif/crates/{afif-time,afif-taxonomy,afif-model,afif-library,afif-review}`.

NOT done in this session:
- `cargo xtask ci` was not run by the agent that wrote this file (it had file access only, no shell).
  The operator reported that the tests of the untouched clone pass. Re-run it at the start of Step 2 and
  record the result.
- Playing the real proxy in FilmCraft was not checked (see Step 2, check 0).
- Not read: `docs/control-protocol.md`, `docs/agents.md`, `crates/ui-egui/src/{i18n,automation,control}.rs`,
  `standards/*` in storytold/craft-contrib (AGENTS.md says to read them before UI work, naming, licences).
  The `afif-*` sources were not read beyond their manifests, so their public APIs are unverified here.

## 1. Panels and docks

- `crates/ui-egui/src/dock.rs`: `enum PanelKind` (29 variants), `PanelKind::ALL: [PanelKind; 29]`
  (the array length is part of the type: a new variant needs the length bumped), `title()`,
  `from_name()` (matches variant name or title, so `panel.Review` works by name), optional
  `window_shortcut()`. Built-in workspaces are made by `workspace_root(name)` (Assembly, Color, Effects,
  Audio, Captions and Graphics, Script, ...) from `hsplit/vsplit/tabs` over `PanelKind`.
- `crates/ui-egui/src/panels.rs`: `pub mod <panel>;` per panel file in `panels/`, and
  `show(app, ui, p, rect)` dispatches `PanelKind::X => module::show(app, ui, rect)`. Anything not listed
  falls to a "coming in a later milestone" placeholder.
- Panel view state is a serde struct kept in `UiState` (`crates/ui-egui/src/state.rs`, field plus
  `Default` line, e.g. `markers_panel`), so `ui.inspect` / `ui.set` can read it. Persistent layouts store
  `PanelKind` ids, so adding a variant is backward compatible.
- Closest model for a list panel that seeks: `panels/markers_panel.rs` (search box, filter chips,
  `ScrollArea`, one row per marker, click seeks). It calls `session.set_playhead` directly in places; the
  Review panel should dispatch commands instead (AGENTS.md rule 14).

## 2. Commands, shortcuts, automation ids, translation

- Engine commands: `crates/engine/src/commands.rs` (`cmd!(id, label, menu, shortcut, params_doc, enabled,
  run)` for actions; `query!` for read-only). `Session::execute(id, params)` is the entry point; edits go
  through `Session::edit` / `edit_sequence`, which push project snapshots on the undo stack.
- UI-only commands: `UI_COMMANDS` in `crates/ui-egui/src/menus.rs` (`uic!` lines); `menus::invoke` is the
  single entry for menus, shortcuts and the control channel and also does UI side effects (parking
  playback, revealing the playhead).
- Automation ids: every interactive widget calls `app.auto.add_response("<id>", &response, <label>)`
  (the Markers panel uses ids like `markers.row.<marker id>`). Ours: `review.suggestion.<id>`,
  `review.annotation.<id>`, `review.makeAnnotation.<id>`.
- Strings: `tl!("English")` and `tlf!("... {n}", n = ...)`; English only in feature changes.
- Colours and sizes come from `app.tokens` (theme tokens); no hard-coded colours.
- Not verified: how `i18n.rs` registers new keys, and whether Window menu entries are generated from
  `PanelKind::ALL`. Read both before Step 2 changes.

## 3. Markers

`Sequence.markers` is a `Vec<Marker>` sorted by `start`; a `Marker` holds `id`, `start` and `duration`
(ticks), `name`, `comment`, `kind` (`MarkerKind::Comment`, chapters), `color` (preset `Label` or custom
hex), `author`, `url`. Commands: `markers.add` (params `time`, `name`, `comment`, `color`, `author`,
`durationFrames`), `markers.goNext`, `markers.goPrev`, `markers.clearCurrent`, `markers.clearAll`, and
others in `commands.rs` around lines 3030 to 3240. Markers live in the project (undo is free, saved in
the `.fcproj`).

Annotations are not markers: an annotation has topic, tier, modality, state and a history that Warnwatch
stores in `review/annotations.json` and `history/*.jsonl`. Decision W2 below keeps them in the
`afif-review` store, not in `Project`. On the timeline they are drawn as lanes or as derived markers
(Step 4); they are never stored as markers.

## 4. Footage, sequence, seek

- `file.import {paths, bin?, ...}` adds media items to the project.
- `file.newSequence {fromItems: [itemId], ...}` creates a sequence from items (frame rate, size and
  sample rate taken from the clip; check this in Step 2).
- Program monitor seek: `playhead.set {time: ticks | frame | seconds | timecode}` (needs an open
  sequence). Stepping: `playhead.step {frames}`. Source monitor seek: `source.setPlayhead {time | frame |
  seconds}`.
- Risk to test (unverified): `menus.rs` parks playback for step and edit-point commands (`parks_playhead`),
  and `playhead.set` is not in that list. Clicking a suggestion while the program is playing may be
  overwritten by the playback clock. Step 2 must test this and fix it in the way the existing parking
  works, not with a workaround in the panel.

## 5. Where the Review panel goes, and the files that need a registration line

New right-hand panel `Review` (tabs: Suggestions, Annotations, later Patches), docked right of Program in
a new built-in workspace "Review" (Project, Source, Program, Timeline, Review).

New code:
- `crates/engine/src/review.rs` (L4): session-side review state (open cut, store, selection) and the
  `review.*` commands: `review.open {cutDir}`, `review.suggestions` (query), `review.seek {suggestion}`,
  later `review.makeAnnotation`, `review.undo`, `review.redo`. Everything a panel does is a command, and
  every command works headless.
- `crates/ui-egui/src/panels/review.rs` (L5): the panel body.
- Moved-in crates under `crates/` (section 6).

One registration line each in existing files:
- `crates/ui-egui/src/dock.rs`: `PanelKind::Review`, the `ALL` length, `title()`, workspace "Review".
- `crates/ui-egui/src/panels.rs`: `pub mod review;` and the `show` arm.
- `crates/ui-egui/src/state.rs`: `UiState` field and `Default` line.
- `crates/ui-egui/src/menus.rs`: only if a UI command is needed (e.g. open the panel), otherwise none.
- `crates/engine/src/commands.rs` (command list) and the engine `lib.rs` (`mod review`),
  `crates/engine/Cargo.toml` (dependencies on the moved-in crates).
- `xtask/src/main.rs` `LAYERS` (and `docs/architecture.md` section 1): `short()` only strips the
  `filmcraft-` prefix, so a crate named `afif-review` is "not assigned a layer" until it has its own
  entry (e.g. `("afif-review", 2)`). Keep the `afif-` names.
- `ATTRIBUTION.md` (rows for the copied crates) and a one-line note in `docs/`.

## 6. Which `afif-*` crates move in

Manifests read: all five depend only on `serde`, `serde_json` and (library) `sha2`, plus each other, and use
workspace edition, rust-version and `[lints] workspace = true`. FilmCraft's workspace uses edition 2024,
rust-version 1.95, egui 0.37, and already has `serde` and `serde_json`.

| Crate | Layer | Verdict |
|---|---|---|
| `afif-taxonomy` | L0 | moves unchanged (data only) |
| `afif-time` | L0 | moves; used only at the file boundary (section 7). Inside the app, FilmCraft's `Tick` and `FrameRate` are the only time math |
| `afif-model` | L1 | moves unchanged (serde types, schema versions) |
| `afif-library` | L2 | moves; reads the cut's `derived/` behind the manifest gate, masks restricted text. Check that `sha2` is acceptable (below) |
| `afif-review` | L2 | moves; annotation store, history with undo and redo, overlap rules, validator, disk I/O |
| `afif-profile`, `afif-render`, `afif-export`, `afif-pipeline`, `afif-media`, `afif-edits` | L2/L3 | NOT moved in Step 2 to 4. FilmCraft's render and export replace render/export; pipeline and edits come with Steps 5 and 6 as needed |
| `afif-playback`, `afif-engine`, `afif-host`, `afif-ui-egui`, `afif-automation`, apps | L3 to L6 | NOT moved: FilmCraft's playback, engine, UI and automation replace them. The mpv work stays in `~/workspace/afif` as reference |

Things that will need fixing on the way in (unverified until compiled):
- FilmCraft's lint table differs from Afif's. Fix the code; do not add `allow` attributes (rule 13).
- Rule 26: a dependency's licence must be on `standards/licences.md`. `serde`, `serde_json` are in the
  workspace already; `sha2` was not seen in the part of the root `Cargo.toml` that was read. Check
  `Cargo.lock` and the standard before adding it; if it is not acceptable, use what the workspace already
  uses for hashing.
- Tests in moved crates keep their layout; new tests follow rules 27 to 31 (behaviour, relations, one
  integration binary `tests/it/main.rs` per crate).
- `cargo xtask wasm` type-checks every L0 to L4 crate for wasm32; moved crates use `std::fs`, which
  compiles, but run it.

## 7. Ticks and milliseconds (the boundary)

FilmCraft time is `Tick(i64)` at 254 016 000 000 per second; Warnwatch review files store milliseconds.
Inside the app only ticks exist. The conversion happens in one place, `crates/engine/src/review/time.rs`,
used only when review files are read or written.

- ms to ticks is exact: 1 ms = 254 016 000 ticks, so reading never loses anything.
- ticks to ms is not exact for most frame starts: at 24000/1001 a frame is 10 594 584 000 ticks
  (41.708 ms), so frame starts are not whole milliseconds. Writing needs one explicit rounding rule.
- Hypothesis to confirm in Step 3: a start must never round to before its own frame (floor would put a
  frame start into the previous frame). Reading snaps the millisecond value to the nearest frame with
  `FrameRate::snap`; writing uses the rounding that makes `frame -> ms -> tick -> frame_at` return the same
  frame. Check whether `afif-time` already defines this rule (it was written for the same problem) and
  reuse it, rather than inventing a second one.
- Test: every frame boundary of the real proxy (24000/1001, about 72 246 frames) round-trips to the same
  frame, and an annotation read from a Warnwatch file and written back unchanged leaves the file's
  millisecond values byte-identical.

## 8. Branding

- `docs/brand/` holds the ArtCraft marks; `crates/ui-egui/src/brand.rs` includes the wordmark PNGs with
  `include_bytes!`. `docs/brand/LICENSE-brand.txt` allows the marks only inside FilmCraft itself and copies
  of this repository. A modified version that is distributed or published must remove or replace them,
  must not be called ArtCraft, and may say in plain text that it is based on FilmCraft by the ArtCraft team.
- This fork stays on one disk, so nothing has to change today. Before sharing it: replace the marks
  (`brand.rs`, `docs/brand/`), the window and about-box names, and the credits. Not yet searched: other uses
  of the name in `README.md`, `NOTICE`, `packaging/`, `assets/` and `credits.rs`.
- Decision W1: do not rename crates or the `filmcraft_*` identifiers. Only user-visible names change,
  later.

## 9. Decisions made in Step 1

- W1: keep crate names and identifiers (section 8).
- W2: annotations live in the `afif-review` store, with its own history, and `review.undo` / `review.redo`
  commands; the engine's project undo stays for timeline edits. Not stored in `Project`, so the
  Warnwatch files stay the source of truth. Open point for Step 3: whether Ctrl+Z follows panel focus.
- W3: the Review panel is driven only through `review.*` commands, so the CLI, control channel and MCP can
  do everything it does (rule 14).
- W4: suggestion data is the real cut's (3 audio hit groups, 6 visual hit groups in S01E04), read through
  `afif-library` with restricted text masked. No dummy data.
- W9 (WC5): the 9 topics missing from D14's "34" are the human-only rows of `afif-taxonomy`
  (`v1 = false`, spec §12 launch scope): `themes.eating_disorders`, `themes.mental_health`,
  `themes.addiction`, `themes.reproductive_health`, `themes.war_terror`, `themes.discrimination`,
  `sensory.loud_noise`, `sensory.motion`, `sensory.gross_out`. This is **not** a lane bug: the lane
  renderer adds every row of `topics()` (43), not just `v1` (34). A test now pins the 43/34/9 split
  and asserts those nine slugs still have lanes.
- W17 (WC7): Left / Right also nudge the focused handle by one frame (Shift ten), alongside `[` / `]`.
  Arrow keys are FilmCraft's frame-step shortcuts, so they are consumed only while a review handle
  actually has focus; brackets have no binding and never clash.
- W16 (WC7): the synthetic hit list is stored as typed `HitSpan`s, not JSON values: deserialising
  999 values on every paint/interact was what made lane cost grow with total spans, not with drawn
  spans.
- W15 (WC7): a retime does **not** change an annotation's state. Warnwatch's `annotation_put` update
  only replaces `span_ms` (and other fields); only stale evidence asks for a manual re-check.
- W14 (WC7): state buttons mirror Warnwatch's Studio inspector — Validate, Dispute, Draft. The
  backend accepts any of the five valid states from any state and refuses invalid ones; the other
  two (`needs_review`, `needs_changes`) are readable but not offered as buttons because Studio does
  not offer them either.
- W13 (WC6): keyboard retime uses `[` (back) and `]` (forward), one frame each, ten with Shift.
  These keys have no FilmCraft command binding, so no global shortcut was added. A handle click calls
  `request_focus()` on the handle widget; the focused widget id is visible in `ui.inspect`.
- W12 (WC6): snapping candidates are the frame grid, the playhead, and **all** annotation lanes'
  edges (not only the edited lane) — a moment can be cut against any topic. Within 8 px the nearest
  candidate wins, grid as tie-break. Holding **Shift** disables the playhead/neighbour candidates
  and leaves only the frame grid.
- W11 (WC6): an inverted, zero-length or shorter-than-one-frame span is **refused**, not swapped —
  the evidence hit decides the correct direction (Warnwatch todo 21). Negative, non-finite, huge and
  out-of-range values are refused by the command before any write. An `end_ms` beyond the imported
  cut's duration is **clamped** to that duration and then grid-snapped; if that leaves less than one
  frame the call is refused. The >24 h guard rejects absurd values instead of clamping them.
- W10 (WC5): the hits lane is coloured by **tier** (1 `render_green`, 2 `render_yellow`,
  3 `danger`, 4 `playhead`, all theme tokens). `segment` / `timing_untrusted` spans are outlined and
  hatched instead of solid, so they cannot be mistaken for mute-safe word/cue spans. A hit with a
  `hit:` evidence ref gets a small `accent` bar. Restricted groups carry no label. The load check
  repeats real hit spans in memory only through `ui.menu.invoke review.loadTestHits`, and the lane
  header says "Hits · SYNTHETIC LOAD TEST"; it never writes to disk.
- W8 (WC4): annotation lanes are **(a) overlay lanes inside FilmCraft's Timeline panel**, in a band
  reserved above the video tracks. They reuse the Timeline's `Layout` (same playhead, pps and
  scroll), `app.tokens`, `app.auto` and the existing `review.annotations` query — no rewrite of the
  clip widget. Option (b) would duplicate the time axis and zoom inside Review; option (c) markers
  was already ruled out (W2). Lanes are coloured by **state** from theme tokens: `draft` → `text_dim`,
  `needs_review` / `needs_changes` → `render_yellow`, `validated` → `render_green`, `disputed` →
  `danger`. Lane order comes from `afif_taxonomy`'s fixed order via `afif_review::overlap::lanes_for`.
- W7 (WC3): Ctrl+Z / Ctrl+Shift+Z follow the focused panel. With Review focused and no text field
  being edited, they call `review.undo` / `review.redo`; elsewhere they keep the project's edit undo.
- W6 (WC2): `review.makeAnnotation` / `review.annotations` are engine commands; short hit categories
  resolve to spec slugs in the engine, and the panel only shows what the store wrote (section 13).
- W5 (WC1): a Review row seeks by **frame number** at the sequence rate, with the frame chosen by
  `afif_time::Fps::ms_to_frame` (nearest frame, half up). It does not send milliseconds as ticks:
  FilmCraft's `set_playhead` floors a tick to the frame boundary, so half the cut's millisecond
  starts landed one frame early. The panel still stops playback before seeking, as it did before.

## 10. Build steps after this one (one step per session)

Each step ends with `cargo fmt --check`, clippy and tests for the crates changed, `cargo xtask layers` when
dependencies change, a control-channel check (`cargo run -p filmcraft -- --control 9886`, `ui.screenshot`
that is looked at, plus the accessibility tree), a decision line, a roadmap line, and one commit whose
subject starts with a task id (e.g. `WC2: ...`). Say what ran and what did not.

- Step 2, read-only Suggestions panel. Check 0: re-run `cargo xtask ci`; import a copy of the real proxy
  and confirm it plays about 60 s with sound and seeks within about half a second. If not, stop and report:
  the fork premise fails. Then: moved-in crates registered in LAYERS; `review.open`, `review.suggestions`,
  `review.seek`; panel with rows from the real S01E04 cut; click seeks the Program monitor (and the Source
  monitor when that is the active surface); test seeking while playing. Restricted text stays masked in
  rows, tooltips, logs and automation results.
- Step 3, "Make annotation" from a suggestion, written through `afif-review` to `review/annotations.json`
  on a copy of the cut under `scratch/`, with undo and redo, the tick/ms boundary and its tests (section 7).
- Step 4, annotation lanes on the timeline, one per topic in the fixed taxonomy order, drawn from the store.
- Step 5, Patches panel: export a clip range with a rectangle for ComfyUI, import the result into the
  Project panel, compose it over the main track.
- Step 6, "Apply edits and cuts" side panel that skips and mutes during playback.

## 11. Open questions for the operator

- Does Ctrl+Z follow panel focus (Review history) or stay on the timeline? (W2, decide in Step 3.)
- Is `sha2` acceptable under `standards/licences.md`? (section 6)
- Should the Review workspace replace "Assembly" as the default? (Step 2 can leave it opt-in.)

## 12. WC1: the click is frame-accurate (2026-11-28)

- **Verified live**: the control-channel check in `plan/click-check/` (gitignored notebook) opened
  S01E04 in the Review panel, clicked 7 rows across Events / Hits / Visual and read `ui.inspect`
  back. Before the fix, 2 of 7 (`Hits 1`, `Visual 5`) landed one frame early; after, 7 of 7 land on
  `afif_time::Fps::ms_to_frame(start_ms)`. The sequence is 1440x720, 24000/1001. Seeking while
  playing also worked: `ui.playback play`, click `Hits 1` → playback stopped, playhead frame 20195.
  A panel screenshot (`review-hits.png`) and `ui.elements` were read; no AccessKit tree tool was
  available in the control protocol (only the automation registry).
- **Verified by test**: `cargo fmt --check`; `cargo clippy -p filmcraft-ui-egui --all-targets --
  -D warnings`; `cargo test -p filmcraft-ui-egui review` (19 passed). The new regression test
  uses the two real cut starts that used to land early.
- **Written, not run**: no `cargo xtask ci` / `xtask layers` / `xtask wasm` (no dependency or asset
  changes; `filmcraft-time` was already a dependency) and no smoothness measurement of the proxy.
  `standards/accessibility.md` was not present in this checkout, so it was not read.
- Remaining: the direct control-channel `engine.execute playhead.set` still does not park playback
  (`playhead.set` is not in `menus::parks_playhead`); the panel parks it itself. Keep this as an
  open point for Step 2 rather than widening WC1.

## 13. WC2: first annotation (2026-11-28)

Decision W6: `review.makeAnnotation` and `review.annotations` are engine commands; the panel only
sends the hit's already-masked summary (span, category, tier, count, `hit:` ref), and the engine
resolves the short pipeline category to a full spec slug with `afif_taxonomy::slug_for_hit_category`.
The store is `afif-review` (L2), moved in with `afif-model` (L1) and `afif-taxonomy` (L0).

- **Verified live**: on a scratch copy of S01E04 under `plan/click-check/cut/` (the real cut under
  `Documents/test-vision` was never written), selecting `Hits 0` and pressing "Make annotation"
  wrote one annotation to `review/annotations.json`: span `[825170, 827410]`, topic
  `language.profanity` tier 1 count 2, evidence `hit:hit_288dc9c1`, state `draft`, description from
  the topic label, modality `audio`. The 5 annotations already in Warnwatch's fixture were unchanged
  byte-for-byte. The panel draws them newest-first; `ui.elements` listed all 6 `review.annotation.*`
  ids and the screenshot was read (`plan/click-check/annotation.png`).
- **Verified by test**: `cargo fmt --check`; `cargo clippy` for `afif-model`, `afif-taxonomy`,
  `afif-review`, `filmcraft-engine`, `filmcraft-ui-egui` with `-D warnings`; `cargo xtask layers`;
  tests for the five `afif-*` crates and `filmcraft-engine`. The new engine test copies the real
  Warnwatch annotation fixture, makes an annotation through the command, and asserts that no file
  outside `review/` changed and the old annotations are untouched.
- **Written, not run**: `cargo xtask ci` / `assets` / `wasm`; undo/redo, validator and
  `classification.json` (next step); smoothness. No AccessKit tree tool in the control protocol.
- WC2 open points were taken in WC3 (section 14): F5 locale and visual tier. Ctrl+Z focus (W7) was
  decided with the operator.

## 14. WC3: annotation undo/redo and the two WC2 fixes (2026-11-28)

Fixes first:
- F5 description: `AnnotationPatch.cut_locale` now decides which locale gets the topic-label
  template; the other stays pending (null/absent). Warnwatch's `src/shared/description.ts`
  (`applyTopic` and `descriptionsForTopic` with a single `cutLocale`) is the reference. New test
  compares a freshly created annotation's description with a real annotation in the Warnwatch
  fixture. `apply_patch` follows the same rule when the topic changes.
- Visual hits: checked the real `audio/derived/visual_hits.json` — all 6 groups carry `tier`
  (2, 3, 3, 3, 3, 4) and a full spec slug category (`substances.smoking_vaping`, `violence.fighting`,
  `violence.armed_combat`). The panel now shows the tier and enables "Make annotation"; no tooltip
  is needed because nothing is missing.

Undo/redo: `review.undo` / `review.redo` engine commands over `afif-review`'s history; Undo/Redo
buttons in the panel; keyboard routing by W7. No validator or `classification.json` in this step.

- **Verified live**: on the scratch copy under `plan/click-check/cut/`, create → 7 to 8 annotations,
  Undo button → 7, Redo button → 8, Ctrl+Z → 7, Ctrl+Shift+Z → 8, with Review focused. A visual row
  (`vhit_d50d2246fc36`) made a `violence.fighting` tier 3 annotation with only an FR description;
  the screenshot and `ui.elements` were read (`visual.png`, `undo.png`).
- **Verified by test**: `cargo fmt --check`; clippy `-D warnings` for `afif-review`,
  `filmcraft-engine`, `filmcraft-ui-egui`; `cargo xtask layers`; tests for `afif-review` and
  `filmcraft-engine`, including the new locale, visual-topic and undo/redo command tests.
- **Written, not run**: `cargo xtask ci` / `assets` / `wasm`; validator and export (next); smoothness.
- Note: the real cut's `review/annotations.json` was observed with two extra annotations created at
  13:03 local time from the WC2 parameters. They were left untouched; all WC3 writes went to the
  scratch copy. Keyboard routing was checked through the control channel only in `--control-input-only`
  mode, i.e. synthetic keys, not a physical keyboard.

## 15. WC4: annotation lanes on the Timeline, read-only (2026-11-28)

- **Verified live**: on the scratch cut, two lanes (`language.profanity`, `substances.smoking_vaping`)
  and their spans were drawn with the Timeline's own zoom/scroll; lane labels and blue draft spans
  are visible in `plan/click-check/lanes.png`. Clicking `timeline.review.span.ann_1795695302946...`
  selected that annotation in both lane and list and moved the playhead to frame 19788 — the
  `ms_to_frame(825325)` result from WC1. Create / undo / redo changed the drawn span count 3 → 4 →
  3 → 4 without reopening the cut. "All topic lanes" showed 8 lanes in the band; a wheel over the
  band scrolled to later taxonomy lanes (`sex.kissing_romance`, `sex.innuendo`). `ui.elements`
  listed `timeline.review.lane.*` and `timeline.review.span.*` ids.
- **Verified by test**: `cargo fmt --check`; clippy `-D warnings` for `filmcraft-ui-egui`;
  `cargo test -p filmcraft-ui-egui` (review tests and the new real-fixture lane-order test);
  `cargo xtask layers`. Lane order comes from `afif_review::overlap::lanes_for`, which uses
  `afif-taxonomy`'s fixed order; the test asserts it against real Warnwatch annotations.
- **Written, not run**: `cargo xtask ci` / `assets` / `wasm`; smoothness with hundreds of annotations
  was not measured (the drawn set is filtered to the visible x range, with a minimum painted width
  and a true-width hit rect); no physical wheel/keyboard, only control-channel input.
- Empty topics: default shows only lanes with annotations. "All topic lanes" in the Review panel
  shows every taxonomy lane; the band is capped at 8 visible lanes and scrolls with the wheel over
  the band, so all 43 are reachable in taxonomy order (W9).
- Colour choice: **state**, not tier — `draft` = `hot_text`, `needs_review` / `needs_changes` =
  `render_yellow`, `validated` = `render_green`, `disputed` = `danger`. All are theme tokens.
- Next slices, in the order I would do them: (1) hits lane (same read-only span machinery, from the
  masked hit groups); (2) shots lane (scene boundaries from the real cut's frames); (3) drag handles
  on annotation spans, writing spans through a registered command with validation; (4) waveform
  under the lanes (peaks are already cached by the Timeline, but this needs a new lane kind).

## 16. WC5: hits lane and the 34-vs-43 check (2026-11-28)

- **W9 answer**: the nine topics are `themes.eating_disorders`, `themes.mental_health`,
  `themes.addiction`, `themes.reproductive_health`, `themes.war_terror`, `themes.discrimination`,
  `sensory.loud_noise`, `sensory.motion`, `sensory.gross_out`. They are `v1 = false` — human-only in
  the spec §12 launch scope that D14 calls "34". Not filtered by the lane renderer: `lanes()` adds
  all 43 rows of `topics()`. A new test pins 43/34/9 and asserts each human-only slug has a lane.
- **Verified live**: on the scratch cut, `timeline.hits.lane` and `timeline.hits.span.*` ids were
  listed. Clicking `hit_288dc9c1` set `selected_hit` and the playhead to frame 19784, matching
  `ms_to_frame(825170)`; the Review panel's Hits tab highlighted the corresponding row
  (`review-selected.png`). The annotated hit shows an `accent` bar next to its tier colour; the
  unreviewed one does not (`hits-lane-crop.png`). Coordinates use `frame_for_ms` +
  `FrameRate::tick_of`, the WC1 rule.
- **Performance (measured, not asserted in a test)**: real hits visible, `perf.stats.ui` reported
  fps 60.009 and frameMs 16.6641 ms. A clearly labelled **synthetic load test** repeated the real
  hit spans 111× = 999 spans in memory (never on disk); only 51 span elements were drawn — the
  virtualised visible set — and `ui` reported fps 60.196, frameMs 16.6124 ms. Playback shown/dropped
  counters did not move. The load was cleared with `copies: 0`.
- **Verified by test**: `cargo fmt --check`; clippy `-D warnings` for `filmcraft-ui-egui`; the two
  `timeline_review` tests (real-fixture lane order and 43/34/9). `cargo xtask layers` was not re-run
  after WC5 (no dependency changes).
- **Written, not run**: `cargo xtask ci` / `assets` / `wasm`; no physical input, only synthetic
  control-channel events; no timing assertion in any test.
- Next slices, in this order: (1) drag handles on annotation spans through a registered command,
  with snapping to the frame grid, the playhead and neighbouring spans; (2) waveform from
  `peaks.json`; (3) shots lane.

## 17. WC6: retime annotations (2026-11-28)

- Commands: `review.setSpan {cutDir,id,start_ms,end_ms}` and
  `review.nudgeSpan {cutDir,id,edge,frames}`. Both go through `afif-review`'s `update` (one Warnwatch
  `update` history line with before/after), so undo and redo are one step. Warnwatch's
  `annotation_put` update path and todos 12 / 14 / 21 were read first.
- **Verified by test** (real fixture annotations): valid retime snaps both ends to the frame grid;
  inverted, zero-length, negative and >24 h spans are refused with no write; undo/redo work after a
  reload from disk; a nudge is one undo step; untouched annotations stay identical.
- **Verified live** (scratch cut only): dragging an out handle moved the span end from 826576 ms to
  839714 ms = frame 20133, exactly on the frame grid; Shift (properly sent) kept only grid snapping.
  Undo restored the original, redo restored the retime. Clicking the handle moved real focus
  (`ui.inspect.keyboardFocus`: active, label "Profanity end handle"); `]` moved the focused edge one
  frame (839756) and `Shift+]` ten frames (840173). `ui.elements` listed `…span.<id>.start/.end`
  ids, and the screenshot was read (`retime.png`). A drag with snapping on earlier landed exactly on
  the playhead's 842300 ms, confirming todo 12's rule.
- **Lane cost per frame (not vsync fps)**: real hits `perf.stats.ui.reviewLaneMs` 0.4088 ms; the
  labelled synthetic load test (999 spans, 51 drawn) 2.9808 ms; fps stayed about 60 in both.
- **Written, not run**: Escape-cancel and preview-only-without-write are implemented (the write is
  only on `drag_stopped`, Escape sets `cancelled`) but the control channel cannot hold a pointer
  down across a separate key request, so they were not driven live. `cargo xtask ci` / `assets` /
  `wasm` not run; no physical input. Real cut untouched, `fixtures/` still uncommitted.
- Next slices, in this order: (1) waveform from `peaks.json`; (2) shots lane. The drag handles from
  the earlier ordering are done in this step.

## 18. WC7: annotation inspector and the WC6 follow-ups (2026-11-28)

- Inspector in the Review panel: state buttons (Validate / Dispute / Draft, as Warnwatch's Studio
  exposes), topic menu, EN/FR description and detail editors with a live character count, closed tag
  list (max three), modality override / derived, inline validator issues, and Delete. Every control
  is a registered command — `review.updateAnnotation`, `review.setState`, `review.deleteAnnotation`
  — one Warnwatch-shaped `update` / `delete` history op each. Text gating lives in the store patch
  rules, not in the widget.
- **Verified by test**: engine tests on the real fixture prove valid edits, the 140-char cap,
  invalid-state refusal, retime keeping `validated`, delete-with-undo preserving evidence, and
  untouched annotations staying identical. Two headless egui tests feed raw pointer events:
  press → move → Escape → release leaves the file and history unchanged; press → move → release
  writes exactly one history op. A third asserts the inspector controls are drawn with real rects.
- **Verified live** (scratch only): `review.setState` wrote `validated` plus `reviewed_ms/by`;
  `review.updateAnnotation` changed the FR description and left the state alone;
  `review.deleteAnnotation` removed it and undo restored the evidence `hit:hit_288dc9c1`.
- **WC6 follow-ups**: (1) headless Escape/commit tests above; (2) lane cost grew with *total* spans
  because 999 JSON values were deserialised on every paint and interact — the load list is now typed
  `HitSpan`s. Re-measured `perf.stats.ui.reviewLaneMs`: real hits **0.2535 ms**, synthetic 999-span
  load **1.4281 ms** (was 0.4088 / 2.9808 ms); (3) W11 refined: >24 h values are refused, an end
  beyond the cut duration is clamped then grid-snapped, inverted is refused — code, test and text
  agree; (4) Left / Right now nudge the focused handle one frame (Shift ten) alongside `[` / `]`,
  and are consumed while that handle has focus so FilmCraft's frame-step shortcut does not also run;
  (5) the two annotations in the real cut created around 13:03 carry the WC2 test params (span
  `[825170, 827410]`, `language.profanity`, evidence `hit:hit_288dc9c1`, both locales filled). They
  were not written by any WC3–WC7 check and were not touched.
- **Written, not run**: the inspector buttons themselves were not clicked live — in the running
  docked layout the annotation rows/inspector fell outside the visible panel, so a synthetic click
  could not reach them; the same controls were exercised headlessly. Arrow-key clash was checked in
  code, not with a physical keyboard. `xtask ci` / `assets` / `wasm` not run. Real cut untouched;
  `fixtures/` uncommitted.
- Next slices: waveform from `peaks.json`, then shots lane.

## 19. WC8: reachable inspector and waveform (2026-11-28)

- **W18:** the Review panel body is one vertical scroll area (horizontal shrink on), rows and text
  fields are clipped to the panel width, and selecting an annotation calls `scroll_to_me` on the
  inspector header plus `request_focus` on the cut-locale description. Suggestions, annotations and
  inspector are reachable at the default and a small dock size. `auto_shrink([false,false])` had made
  the content 399 px wide inside a 254 px panel — that is why the WC7 inspector was unreachable.
- **W19:** Draft / Validate / Dispute set those states directly, matching Warnwatch's Studio.
  `needs_review` and `needs_changes` are **not reachable yet** from this app; the command accepts
  them, but no button sets them. They remain readable from Warnwatch files.
- Waveform: drawn under the lanes from `afif-library::Peaks`, one min/max column per pixel, visible
  range only, sharing Timeline zoom/scroll/playhead. Values at or above 1.0 are clamped to full
  height (real peaks exceed 1.0). Missing `peaks.json` draws nothing and the Review panel says why.
- **Verified live** (scratch only): state buttons clicked through `ui.click` wrote validated →
  disputed → draft to `annotations.json`; the FR description was focused, edited and saved to
  "Description éditée pour WC8."; the topic menu changed the topic; Delete removed the annotation
  and `review.undo` restored it. Screenshots and `ui.elements` were read; controls were scrolled
  into the panel rect before clicking. `timeline.review.waveform` appeared when peaks were present.
- **Verified by test**: fmt, clippy `-D warnings`, `xtask layers`, engine review tests and the two
  headless pointer tests. No timing assertion in any test.
- **Lane cost**: 999 spans still cost more because `hit_rect` did two frame conversions per span
  before culling; it now culls after the first. Re-measured `perf.stats.ui.reviewLaneMs`: real hits
  + waveform **0.2855 ms**, synthetic 999 spans + waveform **0.7594 ms** (was 0.2535 / 1.4281).
  The remaining growth is the O(n) typed-span iteration; it is not worth more restructuring here.
- **Peaks data**: the real S01E04 cut has **no** `review/preview/peaks.json`, so no waveform is drawn
  from it and the panel says why. The Warnwatch fixture `peaks-100-160.json` has 600 values over
  60 s (10/s, max 1.1847); it was copied into the scratch cut for the live check — a completely
  different duration from the ~3013 s cut, so it is not a substitute for real peaks.
- `cargo xtask ci` has not been run or reported by the owner; not claimed.
- Next slice: shots lane.

## 20. WC9: peaks.json generator (2026-11-28)

- **W20:** `review.generatePeaks` runs ffmpeg and ffprobe as external sidecars only. ffprobe first
  validates the proxy (duration and an audio stream) — a truncated MP4 with no moov is refused with
  an actionable error and no worker starts. The real ffprobe duration sets the bin count (10/s);
  there is **no** Warnwatch-style silent 60 s fallback. ffmpeg decodes the proxy to f32le / 8 kHz /
  mono on stdout; the worker folds each 4-byte sample into 100 ms bins as it arrives, so memory is
  O(bins), not O(audio). `-progress pipe:2` drives progress (out_time_ms is microseconds) on a
  separate stderr reader. Cancel and progress live on `Session.peaks_job`, not in the panel.
  `review.peaksProgress` and `review.cancelPeaks` are registered commands. Output is atomically
  written (temp → fsync → rename) with Warnwatch's keys `duration`, `samples`, `peaks`, rounded to
  four decimals. A failure leaves an existing peaks.json untouched. Writes only under
  `<cut>/review/preview/`.
- **Verified live** (scratch copy of the proxy, real cut untouched): proxy validity checked with
  ffprobe (duration 3013.260250 s, AAC audio). "Generate waveform" wrote 30 133 bins from 24 088 488
  samples in **2814 ms**; bins × 100 ms = 3013.3 s, matching ffprobe within one bin (100 ms). Max
  peak in the generated file **0.8281**; independent ffmpeg `astats` peak **−4.523 dB = 0.5941**
  (volumedetect −4.5 dB). The difference is consistent with the 8 kHz mono resampling, not with a
  different binning rule; both numbers are reported rather than reconciled. The waveform is drawn
  over the full ~3013 s timeline (`peaks-full.png` read) and `reviewLaneMs` was **0.4570 ms** with
  it. A second run through `engine.execute` took 3138 ms with the same bin count.
- **Verified by test**: a hostile-input test refuses a missing proxy and a truncated/garbage proxy
  with actionable errors and leaves a pre-existing peaks.json byte-identical; fmt, clippy
  `-D warnings`, engine review tests and headless pointer tests passed. `xtask ci` not run.
- **Written, not run**: cancel was implemented and exposed but could not be driven live — the
  generation finished in ~3 s and the control UI was blocked by an update modal in the cancel
  attempt. No physical keyboard. The two real-cut annotations from ~13:03 were not touched.
- **Open question for the owner (W21, no code):** should the Review panel also offer
  `needs_review` / `needs_changes` toggles? Warnwatch's Studio does not, so this step did not add
  them; the states remain readable from files and settable by command.
- Next slice: shots lane, with its own generator through the same sidecar pattern (do not start yet).

## 21. WC10: shots lane (2026-11-28)

Read first: Warnwatch `src-tauri/src/shots.rs` and `docs/core-objects.md`, `review.rs`, `review/peaks.rs`,
`panels/review.rs`, `timeline_review.rs`, FilmCraft's `scene_detect.rs` (top), `afif-library/cut.rs`, the
engine `Cargo.toml`. `core-objects.md` defines no shot boundaries: shots are GUI-owned derived data, like
the proxy and the peaks. The real cut and the scratch cut carry **no original video**, only
`review/preview/proxy.mp4`.

- **W22:** the scan runs on `review/preview/proxy.mp4`, not on an original video (Warnwatch scans the
  original; none exists in a cut folder here). The proxy is also the picture the reviewer sees. The
  engine has its own sidecar generator and does **not** reuse FilmCraft's `scene_detect`, which decodes
  timeline clips in-process and applies cuts to a sequence; it is a different feature.
- **W23:** shot starts are snapped onto the proxy's own frame grid with `afif_time::Fps` (integer maths, the
  rate read from ffprobe's `r_frame_rate` as an exact fraction), not with Warnwatch's float rounding. A shot
  start is therefore a frame start, and the lane places it with the WC1 frame rule. Warnwatch's other
  constants are kept: scene score 0.30, minimum gap 250 ms, nothing within 100 ms of the start, nothing at or
  after the end.
- **W24:** `review/preview/shots.json` keeps Warnwatch's `warnwatch.shots/1` keys (`format`, `video`,
  `video_bytes`, `duration`, `fps`, `threshold`, `cuts_ms`), so both apps read it. `video` is `proxy.mp4`. A
  scan is **stale** when `video` or `video_bytes` no longer match the proxy; a stale scan is not drawn and the
  panel says so. Consequence: a file written by Warnwatch against an original video reads as stale here, and
  one written here reads as stale there if that cut has an original video. Regenerating is cheap; this is
  logged rather than hidden.
- **W25:** the job type, `probe` and `write_atomic` are **shared with peaks**, not copied (AGENTS rule 9):
  `PeaksJob` / `PeaksProgress` are used under the aliases `ShotsJob` / `ShotsProgress`, and `write_atomic` now
  names the file in its temp name and errors instead of saying "peaks". Renaming the shared types to a neutral
  name is a separate move PR (rule 8). Cancel and progress live on `Session.shots_job`.
- **W26:** commands: `review.generateShots`, `review.shotsProgress`, `review.cancelShots`, and a query
  `review.shots {cutDir}` (`present`, `stale`, `cutsMs`, `durationMs`, `fps`, `threshold`, `skipped`,
  `note`). The reader lives in the engine, not in `afif-library`: the engine has no dependency on it, and the
  panel already reads annotations through a command. A missing file is `present: false`, not an error. A
  hostile entry (negative, fractional, non-number) is skipped and counted; a foreign format, a missing list,
  more than 200 000 cuts or a file over 64 MiB is an error that says to generate the shots again.
- **W27:** the scan reads ffmpeg's stderr to the end with bounded, lossy-UTF-8 line reads, so a long or
  non-UTF-8 line cannot make ffmpeg block on a full pipe. More than 200 000 cuts aborts the run (the threshold
  is firing on noise) and leaves any existing file alone. Not run under `nice` (not portable); ffmpeg gets
  `-threads 4`.
- **Lane (W26 cont.):** the shots strip is the bottom band of the Timeline's review area, under the waveform
  (`split()` now decides all four bands for painting, interaction and wheel). One tick per shot start, frame
  snapped, thinned to at least 3 px apart; only the on-screen range is looked at each frame. A click on a tick
  seeks through `seek_ms`. Automation ids: `timeline.shots.lane`, `timeline.shots.cut.<index>`,
  `review.generateShots`, `review.cancelShots`.

**Status at the end of this session: written and wired, not built.** The session that wrote this had file
access, no shell. Nothing was compiled, linted, tested or run, and nothing was checked live. The module is
declared (`pub mod shots;` in `review.rs`), `Session` has a `shots_job` field, and the four commands are
registered next to the peaks ones in `commands.rs`. Expect compile or lint fixes on the first `cargo check`:
this was written against the code as read, with no compiler.

- Measured on a scratch copy of the real proxy in WC11 below: 416 cuts in 71.41 s, output valid
  (ascending, unique, inside the duration, on the 24000/1001 grid), direct-ffmpeg threshold table
  and cut-vs-control pixel differences recorded there. The spawning code is now covered by a
  real-excerpt integration test.
- Next slice: scenes/siblings from annotation clustering, or snapping the drag handles to shot starts (Warnwatch
  todo 12 names the playhead and neighbours; shot starts are a natural third candidate). Not started.

## 21. WC10 build/CI record (2026-11-29)

- First `cargo check -p filmcraft-engine` passed with no code fixes. `cargo test -p filmcraft-engine review::shots` passed 7 tests; `cargo test -p filmcraft-ui-egui timeline_review` passed 4.
- `cargo xtask ci` initially failed at `fmt --check` (three formatting diffs in the new WC10 code); `cargo fmt` fixed them.
- CI then failed at the workspace test step. Fixes made in WC10 code: `std::time::Instant` → `web_time::Instant` in `review/shots.rs` and `review/peaks.rs` (wasm clock test forbids std Instant); wheel interception narrowed to the lane sub-band and only when lanes overflow, which restored six `timeline_scroll_ui` tests.
- Three CI failures remain and are **not** fixed here:
  1. `profile_root::tests::linux_fences_the_dev_desktop_entry_the_icon_theme_and_the_stable_flatpak` — fails on clean `HEAD` in a separate worktree with a separate target dir (`git worktree add /home/sero/workspace/warncraft-head HEAD`; `cargo test -p filmcraft --bin filmcraft profile_root::tests::linux_fences_the_dev`). Same assertion at `apps/filmcraft/src/profile_root.rs:426`. Note: the package is `filmcraft` (app), not the engine.
  2. `timeline_track_menu_ui::the_empty_part_of_the_header_column_offers_the_dialogs` — fails on clean `HEAD` in the same worktree with a separate target dir (`cargo test -p filmcraft-ui-egui --test it timeline_track_menu_ui`). Same assertion at `crates/ui-egui/tests/it/timeline_track_menu_ui.rs:78`. This is the one most plausibly related to WC10's band layout; the clean-worktree run rules that out.
  3. `graphics::probe::tests::a_test_start_passes_fails_or_dies_as_its_lines_and_exit_say` — flaky: passed alone on clean `HEAD` and on the working tree, failed once inside the full parallel `cargo test --workspace --lib --bins --tests --no-fail-fast` run. A clean-worktree full-suite rerun could not complete because `/tmp` hit its disk quota, so this one is **not** claimed to reproduce on a clean worktree under the full suite; a later green run must not be read as proof it was fixed.
- `cargo xtask ci` is therefore red on this machine for unrelated/flaky reasons; WC10's own tests pass. Commit message says so explicitly.

## 22. W30: focus-on-select reversed (2026-11-29)
- **W18** originally set `inspector_focus = true` on `select_annotation`, which triggered `request_focus` on the description edit. This made `ctx.text_edit_focused()` true in `timeline_review::keyboard`, swallowing `[` / `]` and Arrow keys so spans could not be nudged.
- **Fix:** `select_annotation` still sets `inspector_focus = true` to drive `scroll_to_me` (revealing the inspector), but `inspector()` no longer calls `response.request_focus()`. Keyboard focus stays on the timeline/panel context, allowing bracket nudges.
- **Tests:** Added three headless UI tests in `review_retime_ui.rs` that prove: (a) clicking a timeline span selects it, leaves no text edit focused, and `]` nudges the end edge by exactly one frame; (b) clicking an end handle and pressing `ArrowRight` nudges the edge by one frame; (c) clicking the description field focuses it and allows typing. The tests read the real span before and after the key press and assert the delta equals `fps.frame_to_ms(1) - fps.frame_to_ms(0)`, avoiding invented constants.

## 23. WC11: real-proxy shot scan measured (2026-11-29)

- Ran `review.generateShots` on `plan/click-check/shot-cut` (a scratch copy of the S01E04 proxy;
  the source cut was not written). Wall time **71.41 s**, progress message
  "Found 416 shot boundaries in 71098 ms.", ffmpeg exit status 0 (the command reported `ok: true`).
  First 10 starts (ms): 584, 4588, 363738, 366533, 532574, 536244, 546921, 547547, 559267, 564355.
  Last 10: 2747161, 2750289, 2782571, 2835249, 2949613, 2952658, 2954034, 2954410, 2961625, 2965671.
- `plan/click-check/shots-validate.py` checked all 416: strictly ascending, no duplicates, inside
  `[0, 3013260]`, and every start satisfies `frame_to_ms(ms_to_frame(ms)) == ms` at 24000/1001.
- Direct ffmpeg with the generator's exact arguments (`scale=320:-2:flags=fast_bilinear,
  select='gt(scene,T)',showinfo`): threshold 0.20 → 590 cuts in 74.55 s; 0.30 → 418 in 70.94 s;
  0.40 → 276 in 71.37 s; 0.50 → 141 in 70.99 s. The generator's 416 differs from the direct raw
  418 because it normalises near-duplicate starts (min 250 ms gap, 100 ms from start) and snaps
  to the frame grid.
- Pixel check (`plan/click-check/shots-frame-diff.py`): 12 evenly spread 0.30 starts, frame before
  vs frame at start, mean absolute RGB difference; 12 control midpoints between adjacent starts.
  Cut starts averaged **79.559**, control **2.502** (medians 60.474 vs 1.651). This reports the
  difference only; the 0.30 default was not changed.
- Test: `crates/engine/tests/shots_excerpt.rs` runs the real generator on a 30 s excerpt containing
  five starts, skips with a clear message when `WARNCRAFT_SHOT_EXCERPT` is unset or ffmpeg is
  missing, and asserts `ok`, ascending frame-aligned starts, at least two starts, and equality with
  the direct ffmpeg count for that excerpt. The excerpt is untracked scratch under
  `plan/click-check/shot-excerpt/` and is read from that env var.

## 24. WC12: snap retime drags to shot starts (2026-11-29)

- `nearest_shot(shots, ms, tolerance_ms)` in `timeline_review.rs` uses `partition_point` (binary
  search), so the 416 real shot starts cost O(log n) per dragged edge, not a linear scan. Shot
  starts are a third snap candidate in `snap_edge`, after the playhead and before annotation edges;
  the closest candidate wins, and on an exact tie the preference is playhead, shot, annotation.
  Shift still disables all non-grid candidates; stale or missing shots add nothing.
- The real Item C `shots.json` (416 starts) is copied to
  `fixtures/review-fr-s01e04/review/preview/shots.json` for the headless test. No proxy video was
  copied into fixtures.
- Tests: unit tests for `nearest_shot` (empty, exact, between, outside tolerance, ends, tolerance
  0), a headless raw-pointer test proving a drag snaps to a real shot, Shift uses the frame grid,
  and stale shots also use the grid, plus a control-channel check (`item-d-result.md`) where a drag
  landed exactly on shot 815523 ms and Shift did not.
- **Item C recall caveat:** the scan's precision was measured (cuts differ by 79.6 vs control 2.5
  mean absolute RGB difference at 0.30); recall (missed cuts) is unmeasured.

## 25. WC13: scenes and siblings from annotation clustering (2026-11-29)

- W31: a scene is the transitive closure of **strictly overlapping** annotation spans, derived from
  `afif_review::overlap::clusters` and never stored (Warnwatch F1: no scene id). Touching spans stay
  separate scenes, matching `overlaps()` (`start < other.end && other.start < end`).
- The Review panel annotation list is grouped under scene headers with the union span and a topic
  count; the inspector shows "Also in this scene" chips, one per sibling, each selecting that
  annotation. Automation ids: `review.scene.<index>`, `review.sibling.<annotation id>`.
- Live on the scratch cut: the five real fixture annotations produced five scene headers; after two
  spans were made to overlap, the header count dropped to four and selecting the first annotation
  showed `review.sibling.ann_1795695369977_3a44be33` (`scenes.png` read).
- Unit test `scenes_cluster_overlapping_annotations_from_a_real_fixture` uses the real fixture:
  five separate scenes normally, one scene with five ids when spans overlap.

## 26. WC14: validator diff (written before code)

`crates/afif-review/src/validate.rs` vs Warnwatch `src-tauri/src/export.rs::validate_annotations`:
- **Codes differ**: ours `span`/`topic`/`tier`/`description_len`/`same_topic_overlap`; Warnwatch `bad_span`/`unknown_topic`/`tier_range`/`description_missing`/`description_too_long`/`topic_overlap`/`merge_candidates`. Adopt Warnwatch's codes.
- **Include filter missing**: Warnwatch validates only included annotations (validated/disputed, plus draft/needs_* when include-unvalidated is on); ours validates every annotation. Adopt.
- **Locale rule missing**: Warnwatch errors when the cut locale is unknown and requires `description[locale]` with a template hint; ours only checks length of every locale. Adopt.
- **Global span missing**: Warnwatch errors on `global: true`; ours ignores it. Adopt.
- **Restricted text missing**: Warnwatch errors when description/detail contains restricted vocabulary; ours has no check. Adopt via SHA-256 digests only (see below), never by carrying text.
- **Overlap rule differs**: ours uses pairwise `same_topic_overlaps`; Warnwatch compares each span to the running maximum end (so A=[0,100], B=[10,20], C=[30,40] reports B and C) and treats touching spans as legal. Adopt Warnwatch's rule.
- **merge_candidates missing**: Warnwatch warns (never auto-merges) for same-topic, same-tier spans < 10 s apart. Adopt.
- **Extra local checks**: ours also checks format, state, modality, tags and negative timestamps. These are useful and stay, with our own codes.
- **Restricted vocabulary source**: Warnwatch reads restricted words from `hits.json` and the wordlist. We must not leak them. Decision: `afif-library` reads only manifest-verified `hits.json` bytes, collects lowercase restricted group texts, and returns SHA-256 digests. The validator tokenises human text, hashes each token and the whole trimmed string, and reports only a code/message. No restricted text reaches UI, logs or export.

## 27. WC14: validate and export classification.json (2026-11-29)

- W32: validation and export follow Warnwatch's rules; restricted vocabulary is supplied as SHA-256
  digests from manifest-verified `hits.json`, never as text, and the validator tokenises human text
  before hashing. The wordlist-file path is intentionally not followed (outside the cut). Messages
  contain codes and field names only.
- Writer moved in as `crates/afif-export` (L3) from the afif donor: `warnwatch.classification/1`,
  Warnwatch field names/order, `validated → verified`, `disputed → disputed`, drafts excluded or
  `draft` with the toggle, events sorted by `(start, end)`, per-category union summary, `frequency:
  null`, atomic write to `<cut>/classification.json`. Both engine commands use the automation
  write-root guard.
- Live on the scratch cut: `review.validate` returned no issues; after two annotations were set to
  `validated`, `review.exportClassification` exported 2 events with one `merge_candidates` warning;
  annotations.json, proxy.mp4 and hits.json were byte-identical after the export. The
  `classification.json` head and the Export panel screenshot (`wc14-export.png`) were read.
- Tests in `crates/afif-export/tests/it/main.rs` on the real FR fixture: draft exclusion/toggle,
  validated/disputed mapping, inverted/zero span, same-topic overlap vs touching, restricted word
  blocked by digest, two exports identical except `generated_ms`, other files unchanged.
- Out of scope: evidence staleness from `ids.json` (`retired` / `merged_into → evidence_changed`).
  The validator does **not** need it: it validates the stored span/topic/text regardless of whether
  the linked hit changed; a re-check is a human state change.
- Roadmap: next is evidence staleness only if the owner raises it; W21 buttons and Step 5/6 stay parked.

## 28. WC14b: restricted word list (2026-11-29)

- W33: the restricted word list is read from the path in `hits.json` (`wordlist_file`) inside
  `afif-library`, verified against `manifest.json`'s `wordlist_sha256`, and matched with Warnwatch's
  rule (lowercased substring). Restricted transcript lines are still checked. The checker is opaque:
  no pattern, digest or matched text leaves `afif-library`; callers get only `matches()` and a
  `verified` flag. When no trusted source loads, validation adds the warning
  `restricted_vocabulary_unverified` — absence is never read as clean.
- Alternative left as an **owner decision, not built**: have the pipeline emit pattern digests into
  `derived/` so the app need not follow a word-list path at all.
- The failing test was written first (`crates/afif-review/tests/restricted_wordlist.rs`): a
  restricted group's full transcript line plus a restricted word-list entry; the description
  containing that word produced no `restricted_text` before the fix and does after.
- Remaining Warnwatch export test cases ported in `crates/afif-export/tests/it/main.rs`:
  `global_span`, `locale_unknown`, `merge_candidates`, `description_too_long`, disputed mapping and
  category-summary union seconds. Not ported: the Warnwatch test that reads the real word list from
  its own library layout would require shipping restricted patterns outside the cut; the synthetic
  verifier test covers the same behaviour without any real slur.
- Live on a scratch copy with a synthetic restricted group and word list: `review.validate` codes
  `['merge_candidates', 'restricted_text']` and **no placeholder text in any issue message**;
  `review.exportClassification` refused with `restricted_text` and wrote no classification.json.
- **W35 (2026-11-30):** export must not fail open. `review.validate` still reports
  `restricted_vocabulary_unverified` as a warning so the panel does not turn red for it, but
  `review.exportClassification` now treats that code as blocking unless `force:true`, because a
  missing or mismatched word list would otherwise silently drop the main restriction check. The
  refusal tells the user to rebuild the cut's audio stage (refreshing the digest) or to force the
  export.

## 29. W34: known baseline test failure (2026-11-30)

- `profile_root::tests::linux_fences_the_dev_desktop_entry_the_icon_theme_and_the_stable_flatpak` fails on the untouched fork (a9429d82) with the same assertion, also with a clean HOME; left as is.

## 30. W36: intermittent full-suite test failures (2026-12-01)

- `graphics::probe::tests::a_test_start_passes_fails_or_dies_as_its_lines_and_exit_say` and
  `avi_tests::damaged_video_index_entries_lose_no_pictures`: 0/5 failures alone at baseline
  (a9429d82) and 0/5 alone at cab56a97, both with the shared target dir. Each failed once in a full
  parallel `cargo xtask ci` run at cab56a97 (probe: `Died(Report { … done: false }, Some(1))` at
  `apps/filmcraft/src/graphics/probe/tests.rs:127`; AVI: `unrecognised format` at
  `crates/codecs/src/avi_tests.rs:23`). No commit from 1e8bfd32..cab56a97 touches their code or the
  crates they use. Not caused by our commits, left as is.
- Real full-suite runs (`cargo test --workspace --lib --bins --tests --no-fail-fast`, shared target
  dir, sequential): fails in full suite at baseline: graphics probe **1/2**, AVI **1/2**,
  profile_root **2/2**; at HEAD (4f394583): graphics probe **0/1**, AVI **1/1**, profile_root
  **1/1**. An unnamed `filmcraft-export --lib` target failure also appeared once in the HEAD full
  suite; that crate passed 174/174 when run alone. AVI therefore fails at the baseline too: not ours.

## 31. WC18: create an annotation from scratch (2026-12-02)

A reviewer can make an annotation with no machine suggestion behind it. A session that was paused
before finishing wrote the engine half; the next one finished the panel half. The first session had
file access and no shell, so its part was **written, not built** at the time; the build and test
record is at the end of this section.

- **W37:** `review.createAnnotation {cutDir, topic, startMs, endMs, locale?, cutDurationMs?}` makes one
  annotation through `afif-review`'s `create`: state `draft`, no evidence links, the topic's label as
  the description in the cut's own language only (never English by default; F5), the store's default
  tier, one `create` history line. The topic must be a full taxonomy slug (a short hit category such as
  `profanity` is refused: that mapping belongs to `review.makeAnnotation`, whose hit it comes from).
  A span that ends after the cut is **refused**, not clamped; only the span the panel *proposes* is
  clamped. The comparison is in frames, because the cut's length is truncated to a whole millisecond
  while a frame start is rounded, so the last frame can end 1 ms past the length by the clock.
- **W38:** the proposed span (`review::default_span_ms`, wrapped by the panel's `proposed_span`) is the
  sequence's In to Out when **both** marks are set, else two seconds from the playhead; one mark alone
  is ignored. Out is the last frame included: FilmCraft's own `markers.addRangeInOut` and
  `make_subsequence` end a range at `mark_out + one frame` (read in `sequence_tools.rs`), so the span
  does too. The result is on whole frames, inside the cut, at least one frame long.
- **W39:** the Review panel has a topic menu and a New annotation button under Make annotation
  (`review.newAnnotation.topic`, `review.newAnnotation`). The button is disabled until a cut is open,
  its sequence is open and a topic is chosen. The chosen topic is kept between sessions
  (`State.new_topic`). The new annotation is selected and the inspector scrolled to it, so the
  reviewer retimes it with the handles or `[` / `]`. No span or tier is asked for up front.
- **Not decided by anyone yet, found while reading:** (1) the default tier (1) comes from
  `afif-review` and was **not compared** with Warnwatch's Studio; (2) the inspector shows a tier but
  has **no control to change it** (`review.updateAnnotation` accepts `tier`), so a hand-made
  annotation stays tier 1 from the UI; (3) there is no keyboard shortcut for New annotation.
- **Verified (2026-12-11):** `review.createAnnotation` is registered in `commands.rs`; the engine
  review tests pass (14), as do the panel tests: the `proposed_span` unit test and
  `new_annotation_makes_a_draft_from_a_topic_on_the_playhead_or_the_marks` in `review_retime_ui.rs`
  (the latter drives `markers.markIn` / `markers.markOut` at the playhead when given no time, then
  checks both spans). `cargo test -p filmcraft-ui-egui --test it` is green (877 passed, 8 ignored),
  and fmt and clippy `-D warnings` are clean for `filmcraft-engine` and `filmcraft-ui-egui`. The test
  scrolls the Review panel before clicking New annotation because selecting an annotation scrolls its
  inspector header into view, which can leave the button clipped.
- **Live check (2026-12-11):** against the work copy
  (`work/fr-stranger-things-s01e04-fr-stranger-things-s01e04`) in a `--control 9886` session with
  `FILMCRAFT_AUTOMATION_WRITE_ROOT` set. From the Review panel's Events tab: choosing the topic
  Violence › Torture cruelty and clicking New annotation at the playhead (frame 48) created a draft
  spanning `[2002, 4004]` ms; then `markers.markIn` / `markers.markOut` at frames 24 and 47 and
  another click created one spanning `[1001, 2002]` ms (the out point rounds up to the frame
  boundary). Both appeared in the list, the second selected in the Inspector with its topic and
  tier 1, and the status line confirmed the creation; the cut went from 5 to 7 annotations.
  `annotations.json`, `edits.json` and `history/` were restored from a pre-run snapshot, so the work
  copy is back at 5.
- **Follow-up (2026-12-11):** the Make annotation and New annotation controls are pinned to the foot
  of the Review panel, outside the scroll area. Selecting an annotation scrolls the Inspector into
  view, and that used to push the controls out of the panel, so the next New annotation click landed
  nowhere (the live check above hit it). `review_retime_ui`'s `click_new_annotation` now asserts the
  button is inside `panel.Review` without scrolling before clicking; on the old layout it fails with
  the button at y 450 and the panel starting at y 603. Live recheck on a throwaway reflink copy
  (deleted afterwards; `work/` untouched and identical to its snapshot): the button's rect was
  unchanged before and after each creation while the Inspector scrolled, and the second creation
  from marks `[1001, 2002]` succeeded with no manual scroll — the click that silently failed in the
  first live check. Note the control channel needs `ui.focus {}` first if the window never had OS
  focus, or synthetic clicks land nowhere.
- Scratch only: the real cut was not touched; the work copy is `~/workspace/warncraft/work` with
  `FILMCRAFT_AUTOMATION_WRITE_ROOT` set.

## 32. WC17 follow-up: the first tab is Library (2026-12-11)

- The header's first tab is labelled **Library**; its automation id is `header.mode.library`.
  WC17's `header.mode.import` stays registered on the same tab, so control scripts that click the old
  id keep working. The command is `mode.library`; `mode.import` still dispatches to the same page,
  and `ui.set` takes `mode: "library"` as well as `"import"` (an unknown value still means Edit).
- `Mode::Import` is now `Mode::Library` (old `UiState` JSON loads through a serde alias), and the
  Home (logo) button opens the Library.
- `crates/ui-egui/src/panels/import_mode.rs`, the old Home screen that WC17 stopped rendering but
  still declared, is deleted. Its `import.recent.*` and `import.link.*` elements are gone with it;
  the Media Browser's own Import button is a different thing and stays.
- The tab label uses the new English key `tl!("Library")`; other locales show it in English until the
  translation lands in storytold/craft-i18n.
- Verified: the full `filmcraft-ui-egui` integration suite (877 passed, 8 ignored), its lib suite
  (414 passed, 1 ignored) and clippy `-D warnings`; `links_ui` asserts that both header ids and both
  command ids reach the Library page.

## 33. Step 5 / WC19: patch export and apply (2026-12-11)

Decisions (the step's one-line spec left these open):

- **W18 (file round-trip, no tool contacted):** `review.patchExport {cutDir, rect, startTick,
  endTick}` renders the full-resolution Program frame at the span start (the `file.exportFrame`
  path) and writes `<cut>/review/patches/<job>/frame.png`, `mask.png` (white rectangle on black,
  full frame size) and `patch.json`. The reviewer runs an external inpainting tool (ComfyUI or by
  hand) and brings back one result file; nothing here talks to a server. Export writes go through
  the same write-root guard as every other review write (B2).
- **W19 (apply):** `review.patchApply {cutDir, job, path}` imports the result (`file.import`),
  places it with `timeline.place` on a new top video track for the job span (`audio: false`), then
  sets Motion: a result exactly the rectangle's size lands centred on the rectangle at
  `100 * rect_w / result_w` percent; a full-frame result gets no transform; anything else is
  contain-fitted inside the rectangle. Three undo steps (import, place, transforms), like
  Export Frame's optional import.
- **W20 (span and rectangle):** the span is the selected annotation's, else the In/Out marks, else
  two seconds from the playhead (the New annotation proposal). The rectangle is fractions of the
  frame, drawn by dragging on the Program monitor while armed (the panel's Draw button gives it
  the picture instead of the clip overlays), fine-tuned with X/Y/W/H percent fields, or preset
  (Full frame, Center half). It persists between sessions, like `new_topic`.
- **Verified:** 4 engine tests in `crates/engine/src/review/patch.rs` (export writes frame, mask
  pixels and sidecar and lists the job; bad rects and inverted spans write nothing; a crop result
  applies at position `[64, 36]` scale 100 on a new top track over the span; a full-frame result
  needs no transform) and 2 panel tests in `review_retime_ui.rs` (preset → export button → apply
  round trip; armed drag on `program.picture` sets the rectangle). Engine lib 998 passed, ui-egui
  integration 879 passed / 8 ignored, ui lib 414 passed, clippy `-D warnings` and fmt clean. No
  dependency or asset changes; `cargo xtask wasm` not run (target not installed, §29 baseline).
- **Live check (2026-12-11)** on a throwaway reflink copy (deleted after; `work/` identical to its
  snapshot): marks at frames 24/47, armed drag at 25%–75% of the picture set
  `patch_rect = [0.25, 0.25, 0.5, 0.5]` and drew the rectangle on the Program monitor; Export
  wrote `patch_1796982763973_3a02d183` (rect 720×360 at 360,180 of 1440×720, span ticks for
  frames 24–48); an ffmpeg crop-and-blur result applied with `fit: contain`, position `[720, 360]`,
  scale 100, and the blurred logo showed composited in the rectangle. Two control-channel notes:
  `ui.focus {}` first or synthetic clicks land nowhere, and a panel scroll must target the panel's
  middle, not its edge (the edge sits over a field row that does not scroll).

## 34. Step 6 / WC20: apply edits and cuts during playback (2026-12-11)

Decisions (Warnwatch's model, ported from `render.rs`/`profile.rs`):

- **W21 (profile):** `warnwatch.profile/1` lives in the data dir as `review-profile.json` (loaded
  in `Session::start_autosave`, written by `review.profileSet`), starting from Warnwatch's built-in
  default rules. A rule is a topic slug or category prefix, a kind (`ignore`/`warn`+min tier/
  `always`) and an action (`skip`/`mute`/`patch`/`blur`→skip/`none`); exact beats prefix, later
  beats earlier. `review.profile` reads it; the panel edits rules (severity, kind cycle, action
  menu, add/delete) and sends the whole profile back through the command.
- **W22 (plan):** `review.applyPlan` acts on annotations in `draft`/`validated`/`disputed`
  (Warnwatch's approved set for rendering), never on globals. `patch` uses the annotation's
  accepted AI edit over the edit's span (one edit serving several annotations patches once) and
  falls back to a cut with the reason noted — v1 without Warnwatch's run verification/staleness
  checks. The effective plan merges cuts, keeps mutes and patches only outside them, and totals
  union lengths, with a per-edit absorbed note. `review.setApply` stores the ranges in sequence
  ticks on the session (clamped to the sequence); editing the profile clears them.
- **W23 (playback):** forward playback only. `advance_playback` jumps the playhead to a cut's end
  (re-anchoring the clock and restarting audio there, status line says so); the audio mix is
  wrapped to zero samples whose timeline position falls in a mute range. Neither touches the
  project or its undo history, and loop/export-preview bounds still apply around the jump. Patch
  ranges are listed, not played specially: a Step 5 patch is a timeline clip and plays as one.
- **Verified:** 3 engine tests (profile precedence/severity/blur, plan resolution over a crafted
  cut incl. fallback and absorbed notes, setApply tick ranges + profile persistence/validation),
  1 playback lib test (skip jump lands on the cut end and keeps playing; mute zeroing by cursor
  position), 1 panel test (toggle stores the plan, rows listed, toggle off clears). Engine lib
  1001 passed, ui-egui integration 880 passed / 8 ignored, ui lib 415 passed, clippy `-D warnings`
  and fmt clean. No dependency or asset changes; wasm not run (target not installed).
- **Live check (2026-12-11)** on a throwaway reflink copy (deleted after; `work/` identical to
  its snapshot): under the default profile the real cut's plan is empty (its draft annotations sit
  below the warn severities); after adding warn-from-tier-1 profanity→skip and smoking→mute
  rules through `review.profileSet`, the plan resolved 4 cuts and 1 mute, the panel toggle stored
  it, and playback from frame 19766 jumped the first profanity cut (status: "Skipped a cut
  range"). Relaunch confirmed the profile persisted in the data dir (same plan with no re-set).
  The first launch also caught duplicate ScrollArea/widget IDs in the new lists (egui debug
  overlays); both lists now carry explicit `id_salt`s. Mute audibility cannot be checked
  headlessly — the zeroing is unit-tested at the mix wrapper.

## 35. WC18 open points closed: tier control, shortcut, default tier (2026-12-11)

The three undecided points from §31, resolved against Warnwatch's Studio:

- **Default tier (compared, was wrong):** Studio's new-annotation draft starts at tier **2**
  (`AnnotatePanel.tsx` `setDraft({tier: 2, …})`); `afif-review`'s create default is tier 1.
  `review.createAnnotation` now defaults to tier 2 and accepts an optional `tier` (1–4, refused
  outside), so hand-made annotations match Studio without the panel passing anything.
- **Tier control:** the Inspector gains Studio's `t1`–`t4` segmented buttons beside the tier
  label (`review.inspector.tier.{n}`), enabled except for the current tier, writing through
  `review.updateAnnotation` like every other Inspector control. A hand-made annotation is no
  longer stuck at its starting tier.
- **Shortcut:** `review.newAnnotation` is a registered UI command bound to **Cmd/Ctrl+Shift+N**
  (free in both preset tables; Cmd+N, Cmd+Alt+N and Alt+N stay taken), rebindable in Shortcuts
  like every UI command, dispatching to the same creation path as the button. The keys.rs chord
  test now pins it (Cmd+Shift+N is New Annotation, not New Sequence).
- **Verified:** engine tier tests (explicit tier 4 taken, 0/5/9 refused with no write; default
  now asserts 2); panel tests for the tier buttons and for the real key chord (raw press events
  through the harness shortcut path). Engine lib 1002 passed, ui-egui integration 882 passed /
  8 ignored, ui lib 415 passed, clippy `-D warnings` and fmt clean.
- **Live check (2026-12-11)** on a throwaway reflink copy (deleted after; `work/` identical to
  its snapshot): Inspector showed `Profanity · tier 1 [t1][t2][t3][t4]`; clicking `t3` retiered
  the annotation 1 → 3 in `annotations.json`. Choosing Violence › Fistfights in the topic menu
  and pressing Cmd+Shift+N at frame 1000 created a selected draft `violence.fighting` tier 2,
  span `[41708, 43710]` ms, French description — the button's exact result by keyboard.

## 36. Local CI green: profile_root ENOTDIR, ffmpeg vendor_id, wasm target (2026-12-11)

`cargo xtask ci` now passes end to end on this machine (fmt, workspace clippy, workspace tests
and doctests, layers, assets, wasm). Three environment-specific blockers, none of them Warncraft
features, kept it red:

- **`profile_root` overlap test (§29 baseline):** with a real filmcraft installed at
  `/usr/bin/filmcraft`, `canonical_future` met `ENOTDIR` (not `NotFound`) walking ancestors of
  `/usr/bin/filmcraft/profile` and errored before the overlap fence ran, so the refusal lost its
  "must not overlap" wording. Fixed in the code, not the test: `ENOTDIR` now counts as a missing
  component, so the resolved path reaches the fence and refuses properly. A profile nested under
  any plain file gets the fence's answer (or a clear create failure later) instead of a raw OS
  error from the boundary inspection.
- **ffmpeg 9.1 `vendor_id`:** the High-10 export test decodes with `-v warning` and asserted
  empty stderr; ffmpeg 9.1 adds an informational `Discarding stream metadata 'vendor_id'…` line
  for MOV re-encodes. The test now filters exactly that line and still fails on any other
  warning. (The other four empty-stderr sites use `-v error` and were unaffected.)
- **wasm:** installed the `wasm32-unknown-unknown` target (`rustup target add`); `cargo xtask
  wasm` type-checks 36 crates green. This is a machine setup step, not a repo change — a fresh
  clone still needs it before `cargo xtask ci`.

Verified: `cargo xtask ci` exit 0 — fmt clean, workspace clippy `-D warnings`, all workspace
tests and doctests pass (including the previously failing `profile_root` 16/16 and
`h264_high10_and_all_intra_export`), `layers: ok`, `assets: ok (78 assets attributed)`,
`wasm: ok (36 crates)`. One run: nextest is not installed here, so the fallback `cargo test`
path ran, as the log notes.

## 37. B2 closed: what removed `review/` on 2026-11-28 (2026-12-22)

The lost `review/` folder (backlog B2) investigated end to end. **Verdict: a manual copy/move
slip that evening, not code.** The owner confirms moving/copying the cut around 20:15 that night;
no code path in warncraft, afif, the test-vision scripts, or Warnwatch can delete a cut's
`review/`.

Evidence:

- **Timeline corrected.** The original note tied the deletion to 20:17:57. That second is the
  *end of the pipeline run* (`status.json`: `audio.rebuild` 19:17:56Z–19:17:57Z = 20:17:56–20:17:57
  local; `pipeline.log`, `audio/derived/*` last writes match). The cut dir's mtime is that same
  second, so the deletion did **not** happen then — unlinking `review/` would have restamped it.
  The loss window is ~20:18–20:20, immediately after the run, and the only entry removed was the
  pre-existing `review/`; `audio/`, `frames/`, `vision/`, `runs/` kept their run-time mtimes.
  A whole-cut programmatic rewrite would have restamped several entries.
- **The previously unread code, read:** `manifest.py` (only `invalidate()` unlinks one manifest
  file; `write_atomic` renames), `ids.py` (atomic save only), `locate.py`, `siglip_candidates.py`,
  `siglip_filter.py` — no directory removal anywhere. In Warnwatch's Rust, the only production
  recursive delete outside tests is `jobs.rs:301` in `video_add`: it removes a folder it created
  seconds earlier after a failed copy/link, guarded by `if dir.exists() { return Err }` first —
  it cannot reach an existing cut's `review/`. Warnwatch's job runner (`job_run`) only spawns
  `pipeline.py` and emits events. `afif-library` is read-only by design ("This crate never writes
  anything"). `edit_cli.py`'s `rmtree`s target its own run/output/staging dirs. Inside this repo,
  the review writes all go through `afif-review`'s atomic store behind the write-root guard.
- **Negative evidence:** no bash-history commands, journal lines, or Trash entries from that
  window (the Nov 29 restore commands *are* in history — `cp -a` from
  `afif/scratch/s01e04-control/.../review`, verified identical, backup taken, then `chmod -R a-w`).
  The restored folder's own birth time (2026-11-29 14:12:51) matches that restore exactly.
- **Conclusion:** the folder was lost to a manual move/copy operation around 20:15–20:20 on
  2026-11-28 (owner-confirmed). The `FILMCRAFT_AUTOMATION_WRITE_ROOT` guard added afterwards was
  never implicated and stays as defence in depth. B2 is closed; `docs/backlog.md` updated to match.

## 38. External clip edits: export a range, edit anywhere, place it back (2026-12-22)

Stage 1 of the general external-edit workflow (owner decisions: high-quality H.264 intermediate,
returned audio off by default with a per-import toggle, span = selected annotation → In/Out marks
→ playhead, one jobs list in the Patches section):

- **W24 (clip jobs):** `review.clipExport` renders the span through the normal export path
  (H.264, CRF 8, with audio) to `<cut>/review/patches/<job>/range.mp4`, plus the span-start
  `frame.png`/`mask.png` a still job carries. The sidecar gains `"kind": "clip"` (still jobs keep
  `"kind": "patch"`; pre-kind sidecars read as patch). Span and rectangle rules are the still
  flow's, shared through one `job_setup`/`start_frame_and_mask` pair.
- **W25 (apply):** `review.patchApply` now also accepts `audio` (default false; a non-boolean is
  refused). With it on, the result's audio lands on a new audio track via `audioTrack: "new"`
  and the answer names both clips. A result longer than the span is trimmed to it by the placement
  duration; a shorter one is reported (`shorter: true`, and a still counts as one frame, not the
  import default duration) and holds its last frame. Full-frame results still need no transform;
  crop-sized results still fit the rectangle.
- **Panel:** *Export clip range* sits beside *Export patch frame*; job rows show their kind
  (`patch …` / `clip …`) and clip jobs carry an **Audio** checkbox feeding the apply. The
  command-driven path (export, edit externally with anything, apply with any path) works headless.
- **Verified:** 3 new engine tests (clip export files/sidecar/listing; video+audio apply onto new
  tracks at the span; shorter-than-span reporting and the audio-type refusal) and 1 panel test
  (clip export button → job files → apply onto the top track, Audio box offered). Engine lib 1005
  passed, ui-egui integration 883 passed / 8 ignored, ui lib 415 passed, clippy `-D warnings` and
  fmt clean.
- **Live check (2026-12-22)** on a throwaway reflink copy (deleted after; `work/` untouched at 5
  annotations): `review.clipExport` for frames 24–72 wrote a 48-frame 1440×720 H.264 `range.mp4`
  (kind clip in the sidecar, span 1001–3003 ms); an ffmpeg `gblur` pass stood in for the external
  edit; `review.patchApply` with `audio: true` placed it full-frame on a new track with its audio
  clip (`shorter: false`), Properties showed `edited.mp4`, and the blurred logo composited over
  the span. (The panel button itself is covered by the integration test; the live window kept
  snapping small, so the export was driven by command.) Stage 2 — driving `edit_cli.py` from
  Warncraft — stays parked.

## 39. Three review panels: Review, Annotations, Patches & Apply (2026-12-23)

The single Review panel had grown into one long scroll column doing five jobs. It is now three
dockable panels over the same shared `review_panel` state (W26) — every automation id unchanged,
undo routing (W7) extended to all three via `review::owns_focus`:

- **W26 (ontologies):** `Review` keeps cut status + the suggestion lists + the pinned creation
  footer (Make annotation / topic / New annotation). `Annotations` carries the annotation list
  and the full Inspector. `PatchesApply` ("Patches & Apply") carries rectangle tools, both
  exports, the job list, the apply plan/profile, and classification export. Each panel is a thin
  entry point over one `frame()` helper: take state → poll the load → (Review only) the
  waveform/shots header → body → put state back. Polling in all three matters — a load started
  from Library completes whichever panel is drawn.
- **Workspace:** the built-in **Review** workspace now actually docks the three panels stacked
  in the right column (Project | Program | Review/Annotations/Patches & Apply over the Timeline),
  instead of falling through to the Editing default where Review wasn't even present. Saved
  custom workspaces are untouched; old layouts naming `Review` still load.
- **Narrow-panel footer fix (real bug the split exposed):** at ~190px tall, the bottom-Panel
  footer's first row (Make annotation) was painted *under* the scroll area — clicks landed on
  the list row behind it. The footer is now drawn with a bottom-up layout so it always hugs the
  panel foot, and both rows stay visible/clickable at any height worth having.
- **Verified:** the `review_retime_ui` suite (16 tests) against the new layout — harness opens
  the Review workspace so all three panels are front-facing; the click helper scrolls within the
  owning panel (by id prefix) in small steps. `review_band_gate_ui` (2), `workspaces_ui` (7) and
  the dock suites pass. Full ui-egui lib 415 passed, integration 883 passed / 8 ignored, clippy
  `-D warnings` and fmt clean.
- **Live check (2026-12-23)** on a throwaway reflink copy (deleted after; `work/` untouched at 5
  annotations): the Review workspace laid out the three panels stacked at right (screenshot
  reviewed); selecting an annotation in Annotations and clicking Inspector `t3` retiered it 1→3
  in the file; Center-half in Patches & Apply set the preset rectangle.

## 40. Add an episode from the Library UI (2026-12-23)

New episodes no longer need a terminal: the Library gains an end-to-end ingest + processing flow
(owner decisions: link by default, explicit Process step, full stage sequence preselected, rescan
into Processed on completion):

- **W27 (ingest):** `review.addEpisode {libraryRoot, title, videoPath, srtPath?, mode}` ports
  Warnwatch's `video_add` rules into the engine (`crates/engine/src/review/ingest.rs`): slugify
  the title, refuse reserved/scratch names and existing folders, refuse roots outside the
  automation write root, copy the subtitle first and place the video last (link/copy/move) so a
  failure never deletes the only copy with the half-made folder. The folder then scans as a
  pending cut.
- **W28 (processing):** `review.processCut {cutDir, stages?, language?, srtPath?}` runs the
  library root's `pipeline.py` (found via the cut's parent, venv python required) on a background
  thread, one job at a time, parsing its JSON-line events into `Session.pipeline_job` progress
  (stage, message, stage-fraction pct). `review.processProgress` / `review.cancelProcess` /
  `review.processAck` complete the set; cancel kills the child immediately. Defaults to the full
  sequence `asr,rebuild,locate,rebuild,vision`; `subs` joins only when ticked, with its SRT.
- **Panel:** *Add episode…* beside Refresh opens a dialog (title, video/subtitle pickers, Link
  default). Unprocessed cards gain *Process…*, opening the same dialog pre-filled (language and
  SRT hint from the scan). While a run is active the Library header shows stage + % + Cancel with
  a progress bar; on an unseen finish it acks, rescans, switches to Processed, and highlights the
  cut (without loading it). All actions are engine commands, so the CLI/control channel drive
  the identical flow.
- **Verified:** 3 engine tests (slug rules; link + subtitle-copy ingest and duplicate refusal;
  reserved-name/bad-file refusals) and 1 UI test (dialog → linked pending card → Process dialog
  with the default stages). Engine lib 1008 passed, ui-egui lib 415 passed, integration 884
  passed / 8 ignored, clippy `-D warnings` and fmt clean; the wasm-clock guard test caught the
  new module's `std::time::Instant` and it now uses `web_time`.
- **Live check (2026-12-23)** in a throwaway library under `/tmp` (deleted after; `work/`
  untouched): the Add episode dialog rendered as designed; `review.addEpisode` linked a 1-second
  test video into `live-episode-en/`; after rescan the card appeared under Unprocessed with its
  Process… button, and the Process dialog showed the full default stage set. A real pipeline run
  was deliberately not launched live (GPU minutes for a fake clip); start/cancel/progress are
  covered by the engine job shape shared with peaks/shots and the UI test's dialog flow.
- **Fix (2026-12-23, owner report "Start processing does nothing"):** two defects made failures
  silent. (1) The pipeline child's stderr was nulled on spawn, so a pipeline that died before
  speaking JSON (the real case: `PermissionError` creating `<cut>/.pipeline.lock` because the
  whole cut folder still carries November's `chmod -R a-w` — only `review/` was unlocked) left
  the progress message at "Starting…" forever. The job now captures stderr on its own thread
  and folds its tail into the failure message. (2) `start_process` wrote a refusal error into
  `app.ui.library.process_dialog`, which the dialog had already `take()`n mid-frame, so refusals
  vanished with the dialog. It now returns the error to the held draft, which stays open showing
  it. Verified headlessly against the real cut: progress now reads the PermissionError tail.
- **Fix 2 (2026-12-23, "pipeline.py not found under ~/Videos/…"):** pipeline discovery assumed
  `pipeline.py` beside the cut's parent. Cuts added outside the pipeline folder (the owner's
  `~/Videos` episodes vs the pipeline in `~/Documents/test-vision`) were refused before starting.
  Discovery is now: explicit `pipelineRoot` param → `WARNCRAFT_PIPELINE_ROOT` → ancestors of the
  cut → the caller's `libraryRoot` (the Library panel always sends its root), and the refusal
  names every folder tried. Verified headlessly against the real layout: the run starts and the
  pipeline's own plan check answers (a bare rebuild without ASR is refused, by design).
- **Fix 3 (2026-12-23, "not found (looked in: ~/Videos/… ancestors)"):** when the
  Library root itself was `~/Videos` and the pipeline lives in `~/Documents/test-vision`,
  discovery had nowhere else to look. The Library header now has a persistent **Pipeline
  folder** picker (saved in `library.json`, `WARNCRAFT_PIPELINE_ROOT` still overrides, **Auto**
  clears it back to discovery), sent as `pipelineRoot` on every process start. The saved
  round-trip is covered by the Library UI test.
- **Fix 4 (2026-12-24, "This cut has no preview video"):** processing finished but the cut
  couldn't play or seek: `pipeline.py` never writes `review/preview/proxy.mp4` (S01E04's was made
  by hand), and Review's list clicks need it. After a successful pipeline run the job now encodes
  the proxy itself — H.264 CRF 18 + AAC, square pixels, native frame rate, matching S01E04's
  shape — then folds peaks with the waveform runner, both cancellable via the job's cancel.
  Non-fatal by design: a proxy failure warns in the progress line while the derived data stays
  complete and reviewable (just not seekable). A new engine test drives it on a synthetic clip
  (skipped without ffmpeg). Note the owner's S01E01 is also nested one level too deep (Library
  root was the episode folder itself, so the processed cut landed inside it); guidance only, no
  auto-fix, per owner decision.
- **Fix 5 (2026-12-24, "applyPlan: annotations.json not found, but I can see it in Edit"):** a
  freshly processed cut has no `review/annotations.json` until the first annotation is made.
  `review.annotations` tolerates that (empty store) but `review.applyPlan` hard-failed reading
  it, so the Apply panel errored on exactly the cuts nobody has annotated yet — while Edit,
  which reads `audio/derived/`, worked fine. A missing file now plans empty, matching the
  store. Regression test `a_cut_without_annotations_file_plans_empty`; verified against the
  owner's real S01E01 folder (empty plan instead of the error).
- **Fix 6 (2026-12-24, Review panel blank in tall panels):** the WC22 bottom-up creation footer
  consumed the whole remaining height in a tall panel, squeezing the tabs/list scroll area to
  zero — the panel showed only the summary line and footer buttons while the cut was loaded and
  the timeline hits rendered fine. The footer now gets an explicit rect strip at the panel foot
  (78px, wrapped form) and the list the rect above it, deterministic at every panel size;
  regression coverage is the existing short-panel assertion plus the full Review suite.
- **Player in Export (2026-12-24, owner-requested):** Warnwatch's player screen now lives in the
  Export page as a view switch (`export.viewSettings` ⇄ `export.viewPlayer`, persisted as
  `export.view`). Player expands the existing Export preview picture/transport, draws the
  profile plan's merged skip/mute/patch bands over a mini timeline of the sequence's clips
  (aligned, click-to-seek within the export range), and puts the profile rules + plan totals in
  a sidebar with the same Apply-profile toggle as Patches & Apply (`review.setApply` on the
  open cut). Playback applies the plan in Export only in this view — the settings preview keeps
  its plain bounded transport (`advance_playback` gates the skip), and nothing edits the
  timeline. Verified: lib 418 passed, export_ui/interchange/frame it 31 passed, review_retime
  it 17 passed (incl. bands+toggle with a scratch cut), playback it 24 passed, clippy
  `-D warnings`, fmt, wasm32 check. Full it suite not run for this change.
- **Player profile editing (2026-12-25, owner-requested from the Warnwatch screenshot):** the
  Player sidebar's rules are editable, grouped by category like Warnwatch's (collapsed category
  rows; expanding one shows its `category.` prefix rule or the button that adds one, then its
  per-topic rules — each with kind menu, severity, action menu and delete). Edits go through
  `review.profileSet` and rebuild the plan (re-applying when the toggle is on); the profile is
  read directly when no cut is open, since it is a global preference. Also fixed the Player
  summary line rendering raw `{removed:.1}` placeholders (`tlf!` takes no format specs, and
  the counts were never passed). Verified: the scratch-cut Player test now drives expand →
  action-menu change → rebuilt bands and prefix-rule creation; lib 418, review_retime it 17,
  export it 31 passed, clippy `-D warnings`, fmt.
- **Stale stored plan fix + Player ±2s steps (2026-12-25, owner-found):** an annotation added
  while Apply was on refreshed the displayed plan but never the stored playback ranges
  (`session.review_apply` is written only by `review.setApply`), so Player playback played the
  new profanity aloud. `refresh_apply` now re-applies (`setApply`) whenever it rebuilds the
  plan with Apply on — covering create/edit/retier/delete, which all funnel through it — and
  playback tracks the plan its audio was started with (`Playback.apply_seen`), restarting the
  mix when the stored plan changes mid-play. The Player transport also gains −2s/+2s buttons
  (`export.preview.back2s|forward2s`, clamped to the export range like the frame steps).
  Verified: regression test creates a profanity annotation through the shortcut flow with
  Apply already on and asserts the stored plan gains its mute without re-toggling; unit tests
  for the ±2s clamp and the mid-play audio restart; lib 420, review_retime it 18, export it
  31, playback it 25 passed, clippy `-D warnings`, fmt.
- **Player transport placement + per-annotation play-at buttons (2026-12-25, owner-requested):**
  the ±2s steps moved from a row under the transport into the transport row itself as
  double-triangle icon buttons flanking Play (Player view only; frame steps remain outside
  them). Each annotation in Edit gained Warnwatch's open-in-Player button (new `PlayAt` icon:
  play triangle in a monitor frame) — at the right edge of its Annotations-panel row
  (`review.annotation.<id>.openPlayer`) and just past its end on the timeline lane
  (`timeline.review.span.<id>.openPlayer`, only where the span is wide enough to read). Both
  select the annotation, seek to its start, and switch to Export ▸ Player there
  (`open_player_at`). Verified: integration test clicks both buttons and asserts mode, view
  and playhead; lib 420, review_retime it 19, export it 31 passed, clippy `-D warnings`, fmt.








