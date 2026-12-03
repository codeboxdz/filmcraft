//! WC17: the Library page. The old Import screen, replaced: one folder of cuts, scanned through
//! the afif-library gate, with the Pipeline views (Processed / Unprocessed / Rerun) and read-only
//! cards. Selecting a processed card loads the cut through the Review panel's own load path;
//! nothing here launches a job or writes to disk.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Align2, Color32, Rect, Sense, vec2};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::FilmcraftApp;
use crate::native_dialogs::FileDialog;
use crate::theme::Tokens;
use afif_library::{CutSummary, DerivedState, LibraryScan, PendingCut, scan_library};

/// Slot for a library scan: the worker thread writes it, the panel polls it each frame.
pub type LibrarySlot = Arc<Mutex<Option<LibraryScan>>>;

/// The status the Edit and Export surfaces show while no cut is loaded (WC17 tab gating).
pub const NO_CUT_STATUS: &str = "Select a cut in Library first.";

/// The library state file, beside `preferences.json` in the data directory.
pub const LIBRARY_FILE: &str = "library.json";

/// The library root override: wins over the saved value and Warnwatch's setting when set.
pub const ROOT_OVERRIDE_ENV: &str = "WARNCRAFT_LIBRARY_ROOT";

const CARD_H: f32 = 76.0;
const PENDING_H: f32 = 60.0;

/// The Library page's own state: the scanned library, the view on screen and the selection.
/// Only the folder and the view are remembered between sessions; everything else is rebuilt by a scan.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryState {
    /// The library root (folder with one folder per cut). Empty until the user picks one.
    pub root: String,
    /// The Pipeline view on screen: `processed`, `unprocessed` or `rerun`.
    pub view: String,
    /// The cut the user picked last, for the card highlight (the load itself goes through the
    /// Review panel, which owns the loaded cut).
    #[serde(skip)]
    pub selected: Option<String>,
    /// Every cut the last scan found, with the manifest gate applied.
    #[serde(skip)]
    pub cuts: Vec<CutSummary>,
    /// Videos in the library the pipeline has not run on yet.
    #[serde(skip)]
    pub pending: Vec<PendingCut>,
    /// Why part of the scan is missing.
    #[serde(skip)]
    pub problems: Vec<String>,
    #[serde(skip)]
    pub loading: bool,
    #[serde(skip)]
    pub error: String,
    /// True once this session has started its first scan (or decided there is nothing to scan).
    #[serde(skip)]
    pub scanned: bool,
    #[serde(skip)]
    pub slot: LibrarySlot,
}

impl LibraryState {
    /// The library root to scan: `WARNCRAFT_LIBRARY_ROOT` when set (an override, never saved),
    /// else the one remembered here, else Warnwatch's own setting when it exists (read only, never
    /// written), else nothing to scan yet.
    pub fn effective_root(&self) -> String {
        if let Some(over) = env_root(ROOT_OVERRIDE_ENV) {
            return over;
        }
        let remembered = self.root.trim();
        if !remembered.is_empty() {
            return remembered.to_string();
        }
        warnwatch_root().unwrap_or_default()
    }

    /// Read the remembered state. An absent or unreadable file is the default state, never an
    /// error: the Library stays usable and the next Change… writes a fresh one.
    pub fn load(path: &Path) -> Self {
        use std::io::Read as _;
        const MAX_BYTES: u64 = 64 * 1024;
        let Some(bytes) = std::fs::File::open(path).ok().and_then(|file| {
            let mut bytes = Vec::new();
            file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
            (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
        }) else {
            return Self::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    /// Write the remembered state atomically (a temporary file then a rename), so a kill in the
    /// middle of a save cannot leave a truncated file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }
}

/// `WARNCRAFT_LIBRARY_ROOT` / an env value as a usable folder, or `None` when unset or empty.
fn env_root(name: &str) -> Option<String> {
    let value = std::env::var_os(name)?;
    let value = value.to_string_lossy();
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Warnwatch's `library_root` in its own settings file (Tauri's app config dir for the identifier
/// com.warnwatch.app). Read only: this app never writes there.
fn warnwatch_root() -> Option<String> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    let text = std::fs::read_to_string(config.join("com.warnwatch.app").join("settings.json")).ok()?;
    let v = serde_json::from_str::<Value>(&text).ok()?;
    let root = v.get("library_root").and_then(Value::as_str)?;
    (!root.trim().is_empty()).then(|| root.to_string())
}

/// Where the remembered library state lives: beside `preferences.json` in the data directory.
pub fn state_path(session: &filmcraft_engine::Session) -> Option<PathBuf> {
    session.prefs_path.as_ref().and_then(|p| p.parent()).map(|d| d.join(LIBRARY_FILE))
}

/// Read the remembered Library state at launch.
pub fn load_state(session: &filmcraft_engine::Session) -> LibraryState {
    state_path(session).map(|path| LibraryState::load(&path)).unwrap_or_default()
}

/// Save the remembered Library state now. Called as soon as the root changes, so a crash or
/// Ctrl+C right after Change… keeps it; it never waits for a clean exit.
pub fn save_state(app: &FilmcraftApp) {
    let Some(path) = state_path(&app.session) else { return };
    if let Err(e) = app.ui.library.save(&path) {
        log::warn!("saving the library root: {e}");
    }
}

/// Change the library root and save it at once, then let the next frame scan it.
pub fn set_root(app: &mut FilmcraftApp, root: &str) {
    app.ui.library.root = root.trim().to_string();
    app.ui.library.scanned = false;
    save_state(app);
}

/// True when the effective library root is outside the engine's write root, so the review writes
/// this library needs will be refused. Mirrors `engine::review::write_dir`'s confinement.
pub fn outside_write_root(effective: &str, write_root: &Path) -> bool {
    if effective.trim().is_empty() {
        return false;
    }
    let library = PathBuf::from(effective);
    let library = library.canonicalize().unwrap_or(library);
    let guard = write_root.canonicalize().unwrap_or_else(|_| write_root.to_path_buf());
    !library.starts_with(guard)
}

/// Scan the library into [`LibraryState`]; the UI thread only starts the worker and polls the slot.
pub fn scan(app: &mut FilmcraftApp) {
    let root = PathBuf::from(app.ui.library.effective_root());
    if root.as_os_str().is_empty() {
        return;
    }
    app.ui.library.loading = true;
    app.ui.library.error.clear();
    *app.ui.library.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    let slot = Arc::clone(&app.ui.library.slot);
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scan_library(&root)));
        let found = outcome.unwrap_or_else(|_| LibraryScan {
            root: afif_library::CutPath::new(root.clone()),
            cuts: Vec::new(),
            pending: Vec::new(),
            problems: vec!["Scanning the library failed unexpectedly.".to_string()],
        });
        *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(found);
    });
}

/// Takes a finished scan out of the slot.
pub fn poll(app: &mut FilmcraftApp) -> bool {
    if !app.ui.library.loading {
        return false;
    }
    let done = app.ui.library.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    match done {
        Some(found) => {
            app.ui.library.loading = false;
            app.ui.library.cuts = found.cuts;
            app.ui.library.pending = found.pending;
            app.ui.library.problems = found.problems;
            app.ui.library.error.clear();
            true
        }
        None => false,
    }
}

/// Whether a loaded cut makes the Edit and Export surfaces usable (WC17 tab gating).
pub fn cut_loaded(app: &FilmcraftApp) -> bool {
    app.ui.review_panel.detail.is_some()
}

/// Is this processed cut one the Rerun view lists (not verified, or stale)?
pub fn rerun_of(cut: &CutSummary) -> bool {
    !matches!(cut.derived, DerivedState::Verified) || cut.stale
}

/// A short label for a cut's derived state.
pub fn derived_state_label(cut: &CutSummary) -> &'static str {
    match &cut.derived {
        DerivedState::Verified => "verified",
        DerivedState::Absent => "not processed",
        DerivedState::Incomplete(_) => "incomplete",
    }
}

/// Draw the Library page: folder header, view switch, cards. Read-only; selection loads a cut.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    poll(app);
    crate::panels::review::poll_load(app, ui.ctx());
    first_scan(app);
    if app.ui.library.loading || app.ui.review_panel.loading {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    ui.painter().rect_filled(rect, t.radius, t.panel_bg);
    // Everything below lives inside the panel's own rect, never on the window's origin.
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)));
    let ui = &mut child;
    header(app, ui);
    view_switch(app, ui);
    notices(app, ui);
    ui.add_space(4.0);
    list(app, ui);
}

/// The first draw of a session scans the remembered or Warnwatch library folder, if there is one.
fn first_scan(app: &mut FilmcraftApp) {
    if app.ui.library.scanned {
        return;
    }
    app.ui.library.scanned = true;
    scan(app);
}

fn header(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let root = app.ui.library.effective_root();
        let shown = if root.is_empty() { "No library folder yet".to_string() } else { root.clone() };
        let shown_resp = ui.label(egui::RichText::new(&shown).color(app.tokens.text_dim));
        app.auto.add_response("library.root", &shown_resp, &shown);
        let change = ui.add(egui::Button::new(tl!("Change…")));
        app.auto.add_response("library.change", &change, tl!("Change…"));
        if change.clicked() {
            let at = Some(root.clone());
            let opened = app.pick(FileDialog::Folder { at }, |app, paths| {
                if let Some(first) = paths.first() {
                    // Saved now, not on exit: a crash or Ctrl+C right after keeps the folder.
                    set_root(app, first);
                }
                Ok(serde_json::Value::Null)
            });
            if opened.is_err() {
                app.ui.library.error = "The folder picker could not be opened.".to_string();
            }
        }
        let refresh = ui.add(egui::Button::new(tl!("Refresh")));
        app.auto.add_response("library.refresh", &refresh, tl!("Refresh"));
        if refresh.clicked() {
            scan(app);
        }
    });
    // The write guard will refuse this library's review writes: say so here, not when a save fails.
    if let Some(guard) = app.session.automation_write_root.as_ref()
        && outside_write_root(&app.ui.library.effective_root(), guard)
    {
        let text = "edits will be refused: this library is outside the write root";
        let warning = ui.label(egui::RichText::new(text).color(app.tokens.danger));
        app.auto.add_response("library.writeRootWarning", &warning, text);
    }
}

fn view_switch(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let counts = [
            ("processed", "Processed", app.ui.library.cuts.len()),
            ("unprocessed", "Unprocessed", app.ui.library.pending.len()),
            ("rerun", "Rerun", app.ui.library.cuts.iter().filter(|c| rerun_of(c)).count()),
        ];
        let current = match app.ui.library.view.as_str() {
            "unprocessed" => "unprocessed",
            "rerun" => "rerun",
            _ => "processed",
        };
        for (key, label, count) in counts {
            let r = ui.selectable_label(current == key, format!("{label} · {count}"));
            app.auto.add_response(&format!("library.view.{key}"), &r, label);
            if r.clicked() {
                app.ui.library.view = key.to_string();
            }
        }
    });
}

/// Empty states, scan problems and the outcome of the last cut load.
fn notices(app: &FilmcraftApp, ui: &mut egui::Ui) {
    let warn = Color32::from_rgb(220, 150, 80);
    if app.ui.library.effective_root().is_empty() {
        ui.label(egui::RichText::new("Pick the folder that holds your cuts with Change…").color(app.tokens.text_dim));
        return;
    }
    if app.ui.library.loading {
        ui.label("Scanning the library…");
    }
    if !app.ui.library.error.is_empty() {
        ui.colored_label(warn, &app.ui.library.error);
    }
    for problem in app.ui.library.problems.iter().filter(|p| !p.is_empty()) {
        ui.small(problem);
    }
    let review = &app.ui.review_panel;
    if review.loading {
        ui.label("Opening the cut…");
    } else if app.ui.library.selected.is_some() && !review.message.is_empty() {
        ui.colored_label(warn, &review.message);
    }
}

fn list(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let view = app.ui.library.view.clone();
    let pending = app.ui.library.pending.clone();
    let cuts = app.ui.library.cuts.clone();
    let has_root = !app.ui.library.effective_root().is_empty();
    let scanning = app.ui.library.loading;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match view.as_str() {
        "unprocessed" => {
            if pending.is_empty() && has_root && !scanning {
                ui.label("Nothing is waiting to be processed.");
            }
            for cut in &pending {
                pending_card(ui, app, cut);
            }
        }
        "rerun" => {
            let rerun: Vec<&CutSummary> = cuts.iter().filter(|c| rerun_of(c)).collect();
            if rerun.is_empty() && has_root && !scanning {
                ui.label("Every cut is verified and up to date.");
            }
            for cut in rerun {
                card(ui, app, cut, true);
            }
        }
        _ => {
            if cuts.is_empty() && has_root && !scanning {
                ui.label("No cuts found in this folder.");
            }
            for cut in &cuts {
                card(ui, app, cut, false);
            }
        }
    });
}

/// One Unprocessed card: the folder, "Not processed yet", and the video if one was found. Clicking
/// it loads nothing: there is no machine layer to review yet.
fn pending_card(ui: &mut egui::Ui, app: &mut FilmcraftApp, cut: &PendingCut) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), PENDING_H), Sense::click());
    let t = app.tokens;
    ui.painter().rect_filled(rect, 6.0, if response.hovered() { t.hover } else { t.tl_header_bg });
    let painter = ui.painter().with_clip_rect(rect);
    painter.text(rect.min + vec2(12.0, 10.0), Align2::LEFT_TOP, &cut.id, Tokens::semibold(13.0), t.text);
    let lang = cut.language.as_deref().unwrap_or("language not set");
    let video = if cut.video.is_some() { "video found" } else { "no video found" };
    let meta = format!("Not processed yet · {lang} · {video}");
    painter.text(rect.min + vec2(12.0, 32.0), Align2::LEFT_TOP, &meta, Tokens::ui(11.5), t.text_dim);
    app.auto.add_response(&format!("library.pending.{}", cut.id), &response, &cut.id);
}

/// One Processed card: counts, derived state, stale mark and the video; the load happens on click.
fn card(ui: &mut egui::Ui, app: &mut FilmcraftApp, cut: &CutSummary, rerun: bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), CARD_H), Sense::click());
    let t = app.tokens;
    let selected = app.ui.library.selected.as_deref() == Some(cut.id.as_str());
    let bg = if selected {
        t.row_selected
    } else if response.hovered() {
        t.hover
    } else {
        t.tl_header_bg
    };
    ui.painter().rect_filled(rect, 6.0, bg);
    let painter = ui.painter().with_clip_rect(rect);
    painter.text(rect.min + vec2(12.0, 10.0), Align2::LEFT_TOP, &cut.id, Tokens::semibold(13.0), t.text);
    let lang = cut.language.as_deref().unwrap_or("language not set");
    let meta = format!("{lang} · {} hit groups · {} events · {}", cut.hits_count, cut.events_count, derived_state_label(cut));
    painter.text(rect.min + vec2(12.0, 30.0), Align2::LEFT_TOP, &meta, Tokens::ui(11.5), t.text_dim);
    painter.text(rect.min + vec2(12.0, 50.0), Align2::LEFT_TOP, flags_line(cut, rerun), Tokens::ui(11.5), t.text_dim);
    app.auto.add_response(&format!("library.card.{}", cut.id), &response, &cut.id);
    response.clone().on_hover_text(reasons(cut));
    if response.clicked() {
        select_cut(app, cut);
    }
}

/// Video, stale and verification marks for the second line of a card.
fn flags_line(cut: &CutSummary, rerun: bool) -> String {
    let video = if cut.video.is_some() { "video present".to_string() } else { cut.video_problem.clone().unwrap_or_else(|| "no video".to_string()) };
    let mut parts = vec![video];
    if cut.stale {
        parts.push("word list changed since the last build".to_string());
    }
    if rerun && !matches!(cut.derived, DerivedState::Verified) {
        parts.push("not verified".to_string());
    }
    parts.join(" · ")
}

/// Why a cut is in the state it is in, for the card's hover text.
fn reasons(cut: &CutSummary) -> String {
    match &cut.derived {
        DerivedState::Verified => "Derived files verified against the manifest.".to_string(),
        DerivedState::Absent => "No derived files: the pipeline has not run on this cut.".to_string(),
        DerivedState::Incomplete(problems) => format!("Not verified, so no machine data is shown:\n{}", problems.join("\n")),
    }
}

/// Selects a cut and loads it through the Review panel, which owns the loaded cut. Until the load
/// finishes the Edit and Export surfaces stay disabled; a failure leaves them disabled.
fn select_cut(app: &mut FilmcraftApp, cut: &CutSummary) {
    app.ui.library.selected = Some(cut.id.clone());
    let mut review = std::mem::take(&mut app.ui.review_panel);
    review.detail = None;
    crate::panels::review::load_selected(app, &mut review, &cut.path.display_string());
    app.ui.review_panel = review;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("warncraft-library-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        dir
    }

    #[test]
    fn a_changed_root_reloads_from_the_saved_state() {
        let dir = scratch("root");
        let path = dir.join(LIBRARY_FILE);
        let state = LibraryState { root: dir.join("work").to_string_lossy().into_owned(), view: "unprocessed".to_string(), ..LibraryState::default() };
        state.save(&path).unwrap_or_else(|e| panic!("{e}"));
        let restored = LibraryState::load(&path);
        assert_eq!(restored.root, state.root);
        assert_eq!(restored.view, state.view);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_library_outside_the_write_root_is_flagged() {
        let dir = scratch("guard");
        let inside = dir.join("work");
        let outside = dir.join("elsewhere");
        std::fs::create_dir_all(&inside).unwrap_or_else(|e| panic!("{e}"));
        std::fs::create_dir_all(&outside).unwrap_or_else(|e| panic!("{e}"));
        assert!(!outside_write_root(&inside.to_string_lossy(), &dir));
        assert!(outside_write_root(&outside.to_string_lossy(), &inside));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
