//! Review panels: the machine layer of one cut (events, hit groups, visual hits) as a clickable
//! list, the annotations made from it with their inspector, and the patch/apply work — three
//! dockable panels (`Review`, `Annotations`, `Patches & Apply`) over one shared [`State`].
//! Clicking a row seeks the Program monitor to that moment, whichever panel shows it.
//!
//! The data comes from `afif-library`, which owns the manifest gate and the masking of restricted
//! text; this panel only draws what that crate hands out. Loading runs on a worker thread and lands
//! in a shared slot that the panel polls each frame, so a slow disk never blocks the UI thread.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use afif_library::{CutDetail, DerivedState, Event, HitGroup, load_cut_detail};
use afif_model::annotations::Annotation;
use afif_review::overlap::{Span, clusters};
use egui::{Align2, Color32, Rect, Sense, vec2};
use filmcraft_time::{FrameRate, Tick};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::FilmcraftApp;

const ROW_HEIGHT: f32 = 42.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    #[default]
    Events,
    Hits,
    Visual,
}

pub(crate) type Slot = Arc<Mutex<Option<Result<Arc<CutDetail>, String>>>>;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The cut folder the user typed; kept between sessions.
    pub cut_path: String,
    pub tab: Tab,
    #[serde(skip)]
    pub detail: Option<Arc<CutDetail>>,
    #[serde(skip)]
    pub loading: bool,
    #[serde(skip)]
    pub slot: Slot,
    #[serde(skip)]
    pub selected: Option<usize>,
    #[serde(skip)]
    pub annotations: Vec<Value>,
    #[serde(default)]
    pub selected_annotation: Option<String>,
    #[serde(default)]
    pub selected_hit: Option<String>,
    /// Which edge a retime handle last focused; keyboard nudge uses it.
    #[serde(default)]
    pub selected_edge: Option<String>,
    /// True only while a retime handle was the last timeline thing the user touched. Arrow keys
    /// nudge the edge only then; any other selection or press disarms it, so Left/Right go back
    /// to stepping the playhead. Never persisted: a restart starts disarmed.
    #[serde(skip)]
    pub edge_armed: bool,
    /// Synthetic hit copies for the load check only. Never written to disk or shown as data.
    #[serde(skip)]
    pub(crate) debug_hits: Vec<HitSpan>,
    #[serde(skip)]
    pub issues: Vec<Value>,
    #[serde(skip)]
    pub inspector_description_en: String,
    #[serde(skip)]
    pub inspector_description_fr: String,
    #[serde(skip)]
    pub inspector_detail_en: String,
    #[serde(skip)]
    pub inspector_detail_fr: String,
    #[serde(skip)]
    pub inspector_tags: Vec<String>,
    #[serde(skip)]
    pub inspector_modality: String,
    #[serde(skip)]
    pub inspector_override: bool,
    #[serde(skip)]
    pub inspector_focus: bool,
    #[serde(skip)]
    pub peaks_last_ok: Option<bool>,
    #[serde(default)]
    pub include_unvalidated: bool,
    #[serde(skip)]
    pub export_issues: Vec<Value>,
    /// Shot starts in ms (ascending) from `review.shots`. Empty when there is no scan or it is stale.
    #[serde(skip)]
    pub shots: Vec<i64>,
    /// The scan ran on a different proxy than the cut has now, so it is not drawn.
    #[serde(skip)]
    pub shots_stale: bool,
    #[serde(skip)]
    pub shots_last_ok: Option<bool>,
    /// Show every taxonomy topic as a lane, not just the ones with annotations.
    #[serde(default)]
    pub show_all_lanes: bool,
    /// The topic (a full taxonomy slug) that New annotation uses. Kept between sessions, so a
    /// reviewer who marks one kind of moment many times picks it once.
    pub new_topic: String,
    /// The patch rectangle as fractions of the Program frame ([x, y, w, h]). Kept between
    /// sessions like `new_topic`; drawn and dragged on the Program monitor while armed.
    #[serde(default)]
    pub patch_rect: Option<[f64; 4]>,
    /// While true, the Program picture belongs to the patch rectangle: dragging draws, moves and
    /// resizes it instead of the clip overlays. Never persisted.
    #[serde(skip)]
    pub patch_armed: bool,
    /// The cut's exported patch jobs (`review.patches`), newest first. Refreshed on load, export
    /// and apply. Never persisted.
    #[serde(skip)]
    pub patch_jobs: Vec<Value>,
    /// Whether importing a clip result also brings its audio back (off by default). Never persisted.
    #[serde(skip)]
    pub patch_audio: bool,
    /// Whether Export clip range includes audio (on unless turned off here; `None` is the
    /// default-on state). Never persisted.
    #[serde(skip)]
    pub patch_export_audio: Option<bool>,
    /// The last `review.applyPlan` result for the open cut (Step 6). Never persisted.
    #[serde(skip)]
    pub apply_plan: Option<Value>,
    /// Whether "Apply edits and cuts" is on: playback jumps cuts and silences mutes.
    #[serde(skip)]
    pub apply_on: bool,
    /// The player profile as `review.profile` last returned it (`{"name":…,"rules":[…]}`).
    #[serde(skip)]
    pub apply_profile: Option<Value>,
    /// Fingerprint of the annotations + profile the stored plan was built from; the plan is
    /// rebuilt only when it changes.
    #[serde(skip)]
    pub apply_fingerprint: String,
    #[serde(skip)]
    pub lane_scroll: f32,
    #[serde(skip)]
    pub message: String,
}

/// One line of the list, whatever layer it came from. A hit row carries the unmasked-to-the-UI
/// fields an annotation needs; the restricted text is already masked before it reaches here.
struct Row {
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    hit_ref: Option<String>,
    topic: Option<String>,
    tier: Option<u8>,
    count: Option<u32>,
    color: Color32,
    title: String,
    detail: String,
}

/// The three review panels share one state; these are the panels whose focus routes undo here.
pub(crate) fn owns_focus(kind: crate::dock::PanelKind) -> bool {
    matches!(kind, crate::dock::PanelKind::Review | crate::dock::PanelKind::Annotations | crate::dock::PanelKind::PatchesApply)
}

fn frame(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, with_header: bool, body: impl FnOnce(&mut FilmcraftApp, &mut egui::Ui, &mut State)) {
    let mut state = std::mem::take(&mut app.ui.review_panel);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(6.0)));
    let ui = &mut child;
    poll(app, &mut state, ui.ctx());
    // The load status and waveform/shots controls live in the Review panel only; the other two
    // polling here would repeat them in every panel.
    if with_header {
        header(app, ui, &mut state);
    }
    body(app, ui, &mut state);
    app.ui.review_panel = state;
}

/// The Review panel: cut summary, the suggestion lists, and the creation footer.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    frame(app, ui, rect, true, |app, ui, state| {
        let Some(detail) = state.detail.clone() else {
            no_cut(ui, state);
            return;
        };
        ui.label(summary_line(&detail));
        problems(&detail, ui);
        let rows = rows(&detail, state.tab);
        // The creation controls sit at the foot of the panel, outside the scroll area: selecting an
        // annotation scrolls the inspector into view, and that must not push New annotation out of
        // reach (the live check made exactly that click silently fail at the viewport edge). Both
        // regions get explicit rects: the footer's fixed strip at the bottom (two rows, wrapped
        // form included), the list in everything above it. Flow-layout reservations (a bottom
        // Panel, a bottom-up layout) each misbehaved in one panel size or the other.
        let footer_h = 78.0;
        let avail = ui.available_rect_before_wrap();
        let list_rect = Rect::from_min_max(avail.min, egui::pos2(avail.max.x, (avail.max.y - footer_h).max(avail.min.y)));
        let footer_rect = Rect::from_min_max(egui::pos2(avail.min.x, list_rect.max.y), avail.max);
        ui.allocate_rect(list_rect, egui::Sense::hover());
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
        egui::ScrollArea::vertical().auto_shrink([true, false]).show(&mut list_ui, |ui| {
            tab_bar(app, ui, state, &detail);
            list(app, ui, state, &rows);
            if detail.peaks.is_none() {
                peaks_note(app, ui);
            }
            if state.shots_stale {
                ui.label(egui::RichText::new(tl!("Shots are stale: the preview video changed since the scan. Detect them again.")).color(app.tokens.text_dim));
            } else if state.shots.is_empty() {
                ui.label(egui::RichText::new(tl!("No shot boundaries: review/preview/shots.json is missing or lists none.")).color(app.tokens.text_dim));
            }
        });
        ui.allocate_rect(footer_rect, egui::Sense::hover());
        let mut footer_ui = ui.new_child(egui::UiBuilder::new().max_rect(footer_rect).layout(egui::Layout::top_down(egui::Align::LEFT)));
        make_button(app, &mut footer_ui, state, &rows);
        new_annotation(app, &mut footer_ui, state);
    });
}

/// The Annotations panel: the annotation list and the selected annotation's inspector.
pub fn show_annotations(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    frame(app, ui, rect, false, |app, ui, state| {
        if state.detail.is_none() {
            no_cut(ui, state);
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([true, false]).show(ui, |ui| {
            annotation_list(app, ui, state);
            inspector(app, ui, state);
        });
    });
}

/// The Patches & Apply panel: patch/clip exports and results, the apply plan and profile.
pub fn show_patches_apply(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    frame(app, ui, rect, false, |app, ui, state| {
        if state.detail.is_none() {
            no_cut(ui, state);
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([true, false]).show(ui, |ui| {
            patches_section(app, ui, state);
            apply_section(app, ui, state);
            export_section(app, ui, state);
        });
    });
}

fn no_cut(ui: &mut egui::Ui, state: &State) {
    if !state.loading {
        ui.label("No cut open. Paste a cut folder above and press Open.");
    }
}

fn problems(detail: &CutDetail, ui: &mut egui::Ui) {
    if !detail.problems.is_empty() {
        ui.collapsing(format!("{} problems", detail.problems.len()), |ui| {
            for p in &detail.problems {
                ui.label(p);
            }
        });
    }
}

fn peaks_note(app: &FilmcraftApp, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new(tl!("No waveform: review/preview/peaks.json is missing.")).color(app.tokens.text_dim));
}

/// Takes a finished load out of the slot. While one is running, asks for another frame.
fn poll(app: &mut FilmcraftApp, state: &mut State, ctx: &egui::Context) {
    if !state.loading {
        return;
    }
    let done = state.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    match done {
        Some(Ok(detail)) => {
            state.loading = false;
            state.message.clear();
            state.detail = Some(Arc::clone(&detail));
            state.selected = None;
            refresh_annotations(app, state);
            refresh_patches(app, state);
            refresh_shots(app, state);
            open_video(app, state, &detail);
        }
        Some(Err(e)) => {
            state.loading = false;
            state.message = e;
        }
        None => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
    }
}

/// Finishes a load that the Library page started. The Library page draws while this panel may not,
/// and a load is only completed by polling, so the Library page polls on this panel's behalf.
pub(crate) fn poll_load(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let mut state = std::mem::take(&mut app.ui.review_panel);
    poll(app, &mut state, ctx);
    app.ui.review_panel = state;
}

fn start_load(state: &mut State) {
    let path = PathBuf::from(state.cut_path.trim());
    if state.cut_path.trim().is_empty() {
        state.message = "Paste the cut folder first.".to_string();
        return;
    }
    if !path.is_dir() {
        state.message = format!("{} is not a folder.", path.display());
        return;
    }
    state.loading = true;
    state.message.clear();
    let slot = Arc::clone(&state.slot);
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_cut_detail(&path)))
            .map(Arc::new)
            .map_err(|_| "Reading the cut failed unexpectedly.".to_string());
        *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
    });
}

/// WC17: Library selection loads a cut exactly like the panel's Open did — the same command, the
/// same load, the same poll. The Library panel owns the click; the Review panel owns the cut.
pub(crate) fn load_selected(app: &mut FilmcraftApp, state: &mut State, cut_dir: &str) {
    state.cut_path = cut_dir.to_string();
    let _ = app.session.execute("review.openCut", json!({"cutDir": cut_dir}));
    start_load(state);
}

/// Imports the cut's preview video and opens it as a sequence, so the Program monitor shows it.
fn open_video(app: &mut FilmcraftApp, state: &mut State, detail: &CutDetail) {
    let Some(proxy) = detail.preview.proxy.as_ref() else {
        state.message = "This cut has no preview video (review/preview/proxy.mp4): the list works, but a click cannot seek.".to_string();
        return;
    };
    let imported = match app.session.execute("file.import", json!({"paths": [proxy.display_string()]})) {
        Ok(v) => v,
        Err(e) => {
            state.message = format!("The preview video did not import: {e}");
            return;
        }
    };
    let Some(item) = imported["items"].as_array().and_then(|a| a.first()).and_then(serde_json::Value::as_u64) else {
        state.message = format!("The preview video did not import: {}", imported["errors"]);
        return;
    };
    if let Err(e) = app.session.execute("file.newSequence", json!({"name": detail.summary.id, "fromItem": item})) {
        state.message = format!("The sequence could not be created: {e}");
        return;
    }
    // Patch results live in the cut folder, so a freshly loaded sequence gets them back like
    // annotations do, instead of only existing in whichever project session placed them.
    match app.session.execute("review.patchRestore", json!({"cutDir": state.cut_path.trim()})) {
        Ok(v) => {
            let restored = v["restored"].as_u64().unwrap_or(0);
            if restored > 0 {
                state.message = tlf!("{restored} patch result(s) restored onto the timeline.", restored = restored).to_string();
            }
            refresh_patches(app, state);
        }
        Err(e) => state.message = format!("Patch results could not be restored: {e}"),
    }
}

/// Read the cut's annotation list through the command, so the CLI and control channel see the same
/// file as the panel.
pub(crate) fn refresh_annotations(app: &mut FilmcraftApp, state: &mut State) {
    match app.session.execute("review.annotations", json!({"cutDir": state.cut_path.trim()})) {
        Ok(v) => {
            state.annotations = v.get("annotations").and_then(Value::as_array).cloned().unwrap_or_default();
            state.issues = v.get("issues").and_then(Value::as_array).cloned().unwrap_or_default();
        }
        Err(e) => state.message = e.to_string(),
    }
    refresh_apply(app, state);
}

/// Re-read the profile and, when the annotations or profile changed since the stored plan was
/// built, rebuild the plan through `review.applyPlan`. Cheap when nothing changed: the profile
/// query is a session read and the fingerprint is built from the in-memory annotations.
pub(crate) fn refresh_apply(app: &mut FilmcraftApp, state: &mut State) {
    if state.cut_path.trim().is_empty() {
        return;
    }
    if let Ok(v) = app.session.execute("review.profile", json!({})) {
        state.apply_profile = v.get("profile").cloned();
    }
    let mut fingerprint = String::new();
    for a in &state.annotations {
        fingerprint.push_str(&format!(
            "{}|{}|{}|{}|{:?}|{};",
            a.get("id").and_then(Value::as_str).unwrap_or(""),
            a.get("state").and_then(Value::as_str).unwrap_or(""),
            a.get("topic").and_then(|t| t.get("slug")).and_then(Value::as_str).unwrap_or(""),
            a.get("topic").and_then(|t| t.get("tier")).and_then(Value::as_u64).unwrap_or(0),
            a.get("span_ms"),
            a.get("global").and_then(Value::as_bool).unwrap_or(false),
        ));
    }
    fingerprint.push_str(&state.apply_profile.as_ref().map_or_else(String::new, Value::to_string));
    if fingerprint == state.apply_fingerprint {
        return;
    }
    state.apply_fingerprint = fingerprint;
    match app.session.execute("review.applyPlan", json!({"cutDir": state.cut_path.trim()})) {
        Ok(v) => {
            state.apply_plan = Some(v);
            // The displayed plan is fresh, but playback reads the stored ranges
            // (`session.review_apply`), which only `review.setApply` writes. Without this, an
            // annotation made while Apply is on (create/edit/retier/delete all land here via
            // `refresh_annotations`) shows as a band yet never skips or mutes in playback.
            if state.apply_on {
                let _ = app.session.execute("review.setApply", json!({"cutDir": state.cut_path.trim(), "on": true}));
            }
        }
        Err(e) => {
            state.apply_plan = None;
            state.message = e.to_string();
        }
    }
}

/// Select an annotation everywhere and copy its fields into the inspector buffers.
pub(crate) fn select_annotation(state: &mut State, id: &str) {
    let text = |map: Option<&Value>, loc: &str| map.and_then(|m| m.get(loc)).and_then(Value::as_str).unwrap_or_default().to_string();
    let ann = state.annotations.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(id));
    state.selected_annotation = Some(id.to_string());
    state.selected_hit = None;
    state.edge_armed = false;
    state.inspector_description_en = text(ann.and_then(|a| a.get("description")), "en");
    state.inspector_description_fr = text(ann.and_then(|a| a.get("description")), "fr");
    state.inspector_detail_en = text(ann.and_then(|a| a.get("detail")), "en");
    state.inspector_detail_fr = text(ann.and_then(|a| a.get("detail")), "fr");
    state.inspector_tags =
        ann.and_then(|a| a.get("tags").and_then(Value::as_array)).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    state.inspector_modality = ann.and_then(|a| a.get("modality").and_then(Value::as_str)).unwrap_or("audio").to_string();
    state.inspector_override = ann.and_then(|a| a.get("modality_override").and_then(Value::as_bool)).unwrap_or(false);
    state.inspector_focus = true;
}

/// Select the annotation and arm one of its handles, so arrow keys nudge that edge.
pub(crate) fn arm_edge(state: &mut State, id: &str, edge: &str) {
    select_annotation(state, id);
    state.selected_edge = Some(edge.to_string());
    state.edge_armed = true;
    // A handle owns the keyboard; do not hand focus to the description field.
    state.inspector_focus = false;
}

/// Whether Left/Right nudge a span edge (true) or step the playhead (false).
pub(crate) fn arrows_nudge(state: &State) -> bool {
    state.edge_armed && state.selected_annotation.is_some() && state.selected_edge.is_some()
}

/// Consume the nudge keys for the selected annotation, if any. `[` / `]` and Left / Right move the
/// armed edge one frame (Shift ten). Brackets have no FilmCraft binding and always work on the
/// selected annotation. Arrow keys are the engine's frame-step shortcuts, so they are consumed only
/// while a handle is armed (the last timeline interaction); another selection or press disarms it.
/// Returns true only when a key was consumed. The call site gates on an open dialog and a focused
/// text field; here we also refuse when nothing is selected.
pub(crate) fn take_nudge_keys(app: &mut FilmcraftApp, ctx: &egui::Context) -> bool {
    let Some(id) = app.ui.review_panel.selected_annotation.clone() else { return false };
    let handle = arrows_nudge(&app.ui.review_panel);
    let (back, forward, shift) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::OpenBracket) || (handle && i.key_pressed(egui::Key::ArrowLeft)),
            i.key_pressed(egui::Key::CloseBracket) || (handle && i.key_pressed(egui::Key::ArrowRight)),
            i.modifiers.shift,
        )
    });
    if !back && !forward {
        return false;
    }
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            !matches!(
                e,
                egui::Event::Key { key: egui::Key::OpenBracket | egui::Key::CloseBracket | egui::Key::ArrowLeft | egui::Key::ArrowRight, pressed: true, .. }
            )
        })
    });
    let frames = if shift { 10 } else { 1 };
    let frames = if back { -frames } else { frames };
    let edge = app.ui.review_panel.selected_edge.as_deref().unwrap_or("end").to_string();
    let cut = app.ui.review_panel.cut_path.trim().to_string();
    let result = app.session.execute("review.nudgeSpan", json!({"cutDir": cut, "id": id, "edge": edge, "frames": frames}));
    match result {
        Ok(_) => {
            let mut review = std::mem::take(&mut app.ui.review_panel);
            refresh_annotations(app, &mut review);
            app.ui.review_panel = review;
        }
        Err(e) => app.ui.status = e.to_string(),
    }
    true
}

/// Create one annotation from the selected hit row. The row's text is already masked; only its
/// span, topic, tier and durable hit ref cross into the command.
fn make_annotation(app: &mut FilmcraftApp, state: &mut State, row: &Row) {
    let (Some(hit_ref), Some((start, end)), Some(topic), Some(tier)) = (row.hit_ref.as_deref(), row.start_ms.zip(row.end_ms), row.topic.as_deref(), row.tier)
    else {
        return;
    };
    let locale = state.detail.as_ref().and_then(|d| d.summary.language.as_deref()).unwrap_or("en");
    let mut params = json!({
        "cutDir": state.cut_path.trim(),
        "hitRef": hit_ref,
        "startMs": start,
        "endMs": end,
        "topic": topic,
        "tier": tier,
        "locale": locale,
    });
    if let Some(count) = row.count {
        params["count"] = json!(count);
    }
    match app.session.execute("review.makeAnnotation", params) {
        Ok(v) => {
            state.message = v
                .get("annotation")
                .and_then(|a| a.get("id"))
                .and_then(Value::as_str)
                .map_or_else(|| tl!("Annotation created.").to_string(), |id| tlf!("Annotation {id} created.", id = id));
            refresh_annotations(app, state);
        }
        Err(e) => state.message = e.to_string(),
    }
}

/// One cacheable hit span for the lane. Parsing JSON on every paint made lane cost grow with the
/// *total* number of spans, so the load-test copies are stored in this typed form instead.
#[derive(Clone, Debug, Default)]
pub(crate) struct HitSpan {
    pub(crate) id: String,
    pub(crate) start_ms: i64,
    pub(crate) end_ms: i64,
    pub(crate) tier: Option<u8>,
    pub(crate) timing: Option<String>,
    pub(crate) timing_untrusted: bool,
    pub(crate) restricted: bool,
    pub(crate) annotated: bool,
    pub(crate) row: usize,
}

/// Fill a **synthetic, in-memory-only** hit list by repeating the loaded cut's real hit spans at
/// offsets. Used for the lane load check; it is never written to disk and is labelled in the UI.
pub(crate) fn synthetic_hits(app: &mut FilmcraftApp, copies: i64) -> Value {
    let Some(detail) = app.ui.review_panel.detail.clone() else {
        return json!({"error": "open a cut first"});
    };
    let base: Vec<(i64, i64, Option<u8>, bool)> = [&detail.hits, &detail.visual_hits]
        .iter()
        .filter_map(|layer| layer.as_ref())
        .flat_map(|layer| layer.groups.iter())
        .filter_map(|g| Some((g.start_ms?, g.end_ms?, g.tier, g.restricted)))
        .collect();
    let copies = copies.clamp(0, 200);
    let mut out = Vec::new();
    for c in 0..copies {
        for (i, (start, end, tier, restricted)) in base.iter().enumerate() {
            let offset = c * 20_000;
            out.push(HitSpan {
                id: format!("syn_{c}_{i}"),
                start_ms: start + offset,
                end_ms: end + offset,
                tier: *tier,
                timing: Some("word".to_string()),
                timing_untrusted: false,
                restricted: *restricted,
                annotated: false,
                row: 0,
            });
        }
    }
    let count = out.len();
    app.ui.review_panel.debug_hits = out;
    json!({"spans": count, "synthetic": true})
}

/// The frame a cut's millisecond time belongs to, at the sequence rate.
///
/// The pipeline writes a frame start rounded (or truncated) to whole milliseconds. FilmCraft's
/// `set_playhead` floors a tick to the frame boundary, so seeking by ticks lands one frame early
/// whenever the millisecond value sits just before its frame's start. `afif_time::Fps::ms_to_frame`
/// is the nearest-frame rule the review files were written for; seeking by frame number then uses
/// the exact frame boundary.
pub(crate) fn frame_for_ms(rate: FrameRate, ms: i64) -> Option<i64> {
    let fps = afif_time::Fps::new(u32::try_from(rate.num).ok()?, u32::try_from(rate.den).ok()?)?;
    Some(fps.ms_to_frame(ms))
}

/// Moves the Program monitor's playhead. Playback stops first: left running, the playback clock
/// would carry the playhead on from its old anchor and overwrite the seek.
pub(crate) fn seek_ms(app: &mut FilmcraftApp, ms: i64) {
    if app.playback.playing {
        app.stop();
    }
    let Some(frame) = frame_for_ms(app.session.sequence_rate(), ms) else {
        app.ui.status = tl!("The sequence has no valid frame rate to seek by.").to_string();
        return;
    };
    if let Err(e) = app.session.execute("playhead.set", json!({"frame": frame})) {
        app.ui.status = e.to_string();
    }
}

/// Warnwatch's "play from here in the Player": seek to the moment, then open the Export
/// page's Player view on it (switching mode stops any Edit playback first, via `set_mode`).
pub(crate) fn open_player_at(app: &mut FilmcraftApp, ms: i64) {
    seek_ms(app, ms);
    app.set_mode(crate::state::Mode::Export);
    app.ui.export.view = "player".into();
}

fn header(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    // WC17: the cut folder is chosen in the Library; the Review header keeps the load's status.
    if state.loading {
        ui.label("Reading the cut…");
    }
    if !state.message.is_empty() {
        ui.colored_label(Color32::from_rgb(220, 150, 80), &state.message);
    }
    let progress = app.session.execute("review.peaksProgress", json!({})).unwrap_or(json!({"running": false}));
    if progress.get("running").and_then(Value::as_bool) == Some(true) {
        let pct = progress.get("pct").and_then(Value::as_f64).unwrap_or(0.0);
        ui.label(tlf!("Generating waveform… {pct}%", pct = pct.round() as i64));
        let cancel = ui.add(egui::Button::new(tl!("Cancel waveform")));
        app.auto.add_response("review.cancelPeaks", &cancel, tl!("Cancel waveform"));
        if cancel.clicked() {
            let _ = app.session.execute("review.cancelPeaks", json!({}));
        }
    } else if progress.get("ok").and_then(Value::as_bool) != state.peaks_last_ok {
        state.peaks_last_ok = progress.get("ok").and_then(Value::as_bool);
        if state.peaks_last_ok == Some(true) {
            let path = PathBuf::from(state.cut_path.trim());
            if path.is_dir() {
                state.detail = Some(Arc::new(load_cut_detail(&path)));
            }
        }
        if let Some(message) = progress.get("message").and_then(Value::as_str) {
            state.message = message.to_string();
        }
    }
    if state.detail.as_ref().is_some_and(|d| d.peaks.is_none()) && progress.get("running").and_then(Value::as_bool) != Some(true) {
        let generate = ui.add(egui::Button::new(tl!("Generate waveform")));
        app.auto.add_response("review.generatePeaks", &generate, tl!("Generate waveform"));
        if generate.clicked() {
            match app.session.execute("review.generatePeaks", json!({"cutDir": state.cut_path.trim()})) {
                Ok(_) => state.message = tl!("Generating waveform from review/preview/proxy.mp4…").to_string(),
                Err(e) => state.message = e.to_string(),
            }
        }
    }
    shots_controls(app, ui, state);
}

/// Re-read the cut's shot starts through `review.shots`, so the CLI and the control channel see the
/// same file as the lane. A stale scan (the proxy changed since) is kept out of the lane.
pub(crate) fn refresh_shots(app: &mut FilmcraftApp, state: &mut State) {
    state.shots.clear();
    state.shots_stale = false;
    match app.session.execute("review.shots", json!({"cutDir": state.cut_path.trim()})) {
        Ok(v) => {
            state.shots_stale = v.get("stale").and_then(Value::as_bool).unwrap_or(false);
            if !state.shots_stale {
                state.shots = v.get("cutsMs").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
            }
        }
        Err(e) => state.message = e.to_string(),
    }
}

/// Shot detection: progress with Cancel while it runs (the job lives on the session, so it survives
/// leaving this panel) and a button when the cut has no usable scan.
fn shots_controls(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    let progress = app.session.execute("review.shotsProgress", json!({})).unwrap_or(json!({"running": false}));
    if progress.get("running").and_then(Value::as_bool) == Some(true) {
        // Forget the last result so that the finish of this run always reloads the lane.
        state.shots_last_ok = None;
        let pct = progress.get("pct").and_then(Value::as_f64).unwrap_or(0.0);
        ui.label(tlf!("Detecting shots… {pct}%", pct = pct.round() as i64));
        let cancel = ui.add(egui::Button::new(tl!("Cancel shots")));
        app.auto.add_response("review.cancelShots", &cancel, tl!("Cancel shots"));
        if cancel.clicked() {
            let _ = app.session.execute("review.cancelShots", json!({}));
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        return;
    }
    if progress.get("ok").and_then(Value::as_bool) != state.shots_last_ok {
        state.shots_last_ok = progress.get("ok").and_then(Value::as_bool);
        if state.shots_last_ok == Some(true) {
            refresh_shots(app, state);
        }
        if let Some(message) = progress.get("message").and_then(Value::as_str).filter(|m| !m.is_empty()) {
            state.message = message.to_string();
        }
    }
    if state.detail.is_some() && (state.shots.is_empty() || state.shots_stale) {
        let generate = ui.add(egui::Button::new(tl!("Detect shots")));
        app.auto.add_response("review.generateShots", &generate, tl!("Detect shots"));
        if generate.clicked() {
            match app.session.execute("review.generateShots", json!({"cutDir": state.cut_path.trim()})) {
                Ok(_) => state.message = tl!("Detecting shots in review/preview/proxy.mp4…").to_string(),
                Err(e) => state.message = e.to_string(),
            }
        }
    }
}

/// The smallest way to create and step back through annotations: buttons pinned below the list, so
/// selecting an annotation and scrolling its inspector into view never hides them.
fn make_button(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State, rows: &[Row]) {
    ui.horizontal(|ui| {
        let can = state
            .selected
            .is_some_and(|i| rows.get(i).is_some_and(|r| r.hit_ref.is_some() && r.start_ms.zip(r.end_ms).is_some() && r.topic.is_some() && r.tier.is_some()));
        let label = tl!("Make annotation");
        let r = ui.add_enabled(can, egui::Button::new(label));
        app.auto.add_response("review.makeAnnotation", &r, label);
        if r.clicked()
            && let Some(row) = state.selected.and_then(|i| rows.get(i))
        {
            make_annotation(app, state, row);
        }

        let open = state.detail.is_some();
        for (id, text, message) in [
            ("review.undo", tl!("Undo annotation"), tl!("Last annotation change undone.")),
            ("review.redo", tl!("Redo annotation"), tl!("Last annotation change redone.")),
        ] {
            let r = ui.add_enabled(open, egui::Button::new(text));
            app.auto.add_response(id, &r, text);
            if r.clicked() {
                match app.session.execute(id, json!({"cutDir": state.cut_path.trim()})) {
                    Ok(_) => {
                        state.message = message.to_string();
                        refresh_annotations(app, state);
                    }
                    Err(e) => state.message = e.to_string(),
                }
            }
        }
    });
}

/// The span a new annotation starts with. With both an In and an Out mark it is the marked range:
/// Out is the last frame included, as everywhere in FilmCraft, so the span ends one frame after it.
/// Otherwise it runs two seconds from the playhead. One mark alone is not a range and is ignored.
/// The engine's `default_span_ms` clamps it to the cut, on whole frames and at least one frame long.
/// `None` when the sequence has no valid frame rate or no frames.
pub(crate) fn proposed_span(rate: FrameRate, playhead: Tick, mark_in: Option<Tick>, mark_out: Option<Tick>, duration_ms: i64) -> Option<[i64; 2]> {
    let fps = afif_time::Fps::new(u32::try_from(rate.num).ok()?, u32::try_from(rate.den).ok()?)?;
    let at = |t: Tick| fps.frame_to_ms(rate.frame_at(t));
    let marks = match (mark_in, mark_out) {
        (Some(i), Some(o)) => Some([at(i), fps.frame_to_ms(rate.frame_at(o).saturating_add(1))]),
        _ => None,
    };
    filmcraft_engine::review::default_span_ms(fps, at(playhead), marks, duration_ms)
}

/// One topic menu's items: the taxonomy's topics grouped under dim category section titles
/// (SEX, VIOLENCE, …) with a separator between sections, calling `pick` with the chosen topic
/// and closing the menu. Topics are stored grouped by category, so a title is emitted whenever
/// the category changes. The titles are plain labels: they take no clicks and carry no rule.
pub(crate) fn topic_menu_items(auto: &mut crate::automation::Registry, ui: &mut egui::Ui, heading: egui::Color32, mut pick: impl FnMut(&afif_taxonomy::Topic)) {
    let mut category = "";
    for topic in afif_taxonomy::topics() {
        if topic.category != category {
            if !category.is_empty() {
                ui.separator();
            }
            let title = topic.category.to_ascii_uppercase();
            let r = ui.label(egui::RichText::new(&title).color(heading).size(11.0));
            auto.add_response(&format!("review.topicMenu.section.{}", topic.category), &r, &title);
            category = topic.category;
        }
        if ui.button(topic.label_en).clicked() {
            pick(topic);
            ui.close();
        }
    }
}

/// Make an annotation with no suggestion behind it: pick a topic, press New annotation. The span is
/// proposed ([`proposed_span`]) and then retimed with the handles or `[` / `]`; tier, text and state
/// are the store's defaults, which the inspector edits.
fn new_annotation(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    ui.horizontal_wrapped(|ui| {
        let open = state.detail.is_some() && app.session.active_sequence().is_some();
        let topic_label = if state.new_topic.is_empty() { tl!("Topic").to_string() } else { lane_label(&state.new_topic) };
        let mut chosen: Option<String> = None;
        let dim = app.tokens.text_dim;
        let menu = ui.menu_button(topic_label, |ui| topic_menu_items(&mut app.auto, ui, dim, |topic| chosen = Some(topic.slug.to_string())));
        app.auto.add_response("review.newAnnotation.topic", &menu.response, tl!("Topic of the new annotation"));
        if let Some(slug) = chosen {
            state.new_topic = slug;
        }
        let label = tl!("New annotation");
        let button = ui.add_enabled(open && afif_taxonomy::exists(&state.new_topic), egui::Button::new(label));
        app.auto.add_response("review.newAnnotation", &button, label);
        if button.clicked() {
            create_annotation(app, state);
        }
    });
}

/// One `review.createAnnotation`: the chosen topic on the proposed span. The new annotation is
/// selected so the inspector shows it, ready for its handles or its text.
fn create_annotation(app: &mut FilmcraftApp, state: &mut State) {
    let rate = app.session.sequence_rate();
    let playhead = app.session.playhead();
    let Some(seq) = app.session.active_sequence() else {
        state.message = tl!("Open the cut's video first: a new annotation needs a sequence to place it on.").to_string();
        return;
    };
    // The same length the engine checks the span against (truncated to a whole millisecond).
    let secs = seq.duration().seconds();
    let duration_ms = if secs.is_finite() && secs > 0.0 { (secs * 1000.0) as i64 } else { 0 };
    let (mark_in, mark_out) = (seq.mark_in, seq.mark_out);
    let Some([start_ms, end_ms]) = proposed_span(rate, playhead, mark_in, mark_out, duration_ms) else {
        state.message = tl!("The sequence has no frames to annotate.").to_string();
        return;
    };
    let mut params = json!({"cutDir": state.cut_path.trim(), "topic": state.new_topic, "startMs": start_ms, "endMs": end_ms});
    if let Some(language) = state.detail.as_ref().and_then(|d| d.summary.language.clone()) {
        params["locale"] = json!(language);
    }
    match app.session.execute("review.createAnnotation", params) {
        Ok(v) => {
            refresh_annotations(app, state);
            match v["annotation"]["id"].as_str() {
                Some(id) => {
                    select_annotation(state, id);
                    state.message = tlf!("Annotation {id} created.", id = id).to_string();
                }
                None => state.message = tl!("Annotation created.").to_string(),
            }
        }
        Err(e) => state.message = e.to_string(),
    }
}

/// The span a patch job covers, in sequence ticks, and where it came from: the selected
/// annotation's span, else the In/Out marks, else two seconds from the playhead (the same span
/// New annotation proposes). `None` when no sequence is open.
fn patch_span(app: &FilmcraftApp, state: &State) -> Option<(Tick, Tick, String)> {
    let seq = app.session.active_sequence()?;
    let rate = seq.settings.frame_rate;
    let fps = afif_time::Fps::new(u32::try_from(rate.num).ok()?, u32::try_from(rate.den).ok()?)?;
    let frames = |ms: i64| fps.ms_to_frame(ms);
    if let Some(id) = state.selected_annotation.as_deref()
        && let Some(ann) = state.annotations.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(id))
    {
        let span = ann.get("span_ms").and_then(Value::as_array)?;
        let (start, end) = (frames(span.first()?.as_i64()?), frames(span.get(1)?.as_i64()?));
        if end > start {
            return Some((rate.tick_of(start), rate.tick_of(end), tl!("selected annotation").to_string()));
        }
    }
    let secs = seq.duration().seconds();
    let duration_ms = if secs.is_finite() && secs > 0.0 { (secs * 1000.0) as i64 } else { return None };
    let (mark_in, mark_out) = (seq.mark_in, seq.mark_out);
    let [start_ms, end_ms] = proposed_span(rate, app.session.playhead(), mark_in, mark_out, duration_ms)?;
    let from = if mark_in.is_some() && mark_out.is_some() { tl!("In/Out marks") } else { tl!("playhead") };
    Some((rate.tick_of(frames(start_ms)), rate.tick_of(frames(end_ms)), from.to_string()))
}

fn run_export(
    app: &mut FilmcraftApp,
    state: &mut State,
    seq_size: Option<(u32, u32)>,
    span: Option<(Tick, Tick, String)>,
    command: &str,
    wording: &str,
    audio: Option<bool>,
) {
    let (Some((fw, fh)), Some(rect), Some((start, end, _))) = (seq_size, state.patch_rect, span) else { return };
    let (fw, fh) = (i64::from(fw), i64::from(fh));
    let x = ((rect[0] * fw as f64).round() as i64).clamp(0, (fw - 1).max(0));
    let y = ((rect[1] * fh as f64).round() as i64).clamp(0, (fh - 1).max(0));
    let w = (((rect[2] * fw as f64).round() as i64).max(1)).min(fw - x);
    let h = (((rect[3] * fh as f64).round() as i64).max(1)).min(fh - y);
    let mut params = json!({"cutDir": state.cut_path.trim(), "rect": {"x": x, "y": y, "w": w, "h": h}, "startTick": start.0, "endTick": end.0});
    if let Some(audio) = audio {
        params["audio"] = json!(audio);
    }
    match app.session.execute(command, params) {
        Ok(v) => {
            state.message = tlf!("{wording} exported to {dir}.", wording = wording, dir = v["dir"].as_str().unwrap_or_default()).to_string();
            refresh_patches(app, state);
        }
        Err(e) => state.message = e.to_string(),
    }
}

/// The Patches section: rectangle, span, export, and the cut's patch jobs with their results'
/// import. Every action is a `review.patch*` command except the result file picker.
fn patches_section(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    let t = app.tokens;
    egui::CollapsingHeader::new(tl!("Patches")).default_open(true).show(ui, |ui| {
        let seq_size = app.session.active_sequence().map(|q| (q.settings.width, q.settings.height));
        let span = patch_span(app, state);
        let range_text = match (&span, seq_size) {
            (Some((start, end, from)), _) => {
                let secs = |t: Tick| t.0 as f64 / filmcraft_time::TICKS_PER_SECOND as f64;
                format!("{:.1}–{:.1}s · {}", secs(*start), secs(*end), tlf!("from {from}", from = from.as_str()))
            }
            _ => tl!("No span: open the cut's sequence.").to_string(),
        };
        let r = ui.label(&range_text);
        app.auto.add_response("review.patch.range", &r, tl!("Patch span"));
        match state.patch_rect {
            Some(mut rect) => {
                let mut pct = [rect[0] * 100.0, rect[1] * 100.0, rect[2] * 100.0, rect[3] * 100.0];
                ui.horizontal(|ui| {
                    for (i, name) in ["X", "Y", "W", "H"].iter().enumerate() {
                        ui.label(*name);
                        let v = ui.add(egui::DragValue::new(&mut pct[i]).range(0.0..=100.0).speed(0.5).suffix("%"));
                        app.auto.add_response(&format!("review.patch.field.{name}"), &v, name);
                    }
                });
                if pct.iter().zip(&rect).any(|(a, b)| (a / 100.0 - b).abs() > f64::EPSILON) {
                    rect = [pct[0] / 100.0, pct[1] / 100.0, pct[2] / 100.0, pct[3] / 100.0];
                    rect[2] = rect[2].min(1.0 - rect[0]).max(0.005);
                    rect[3] = rect[3].min(1.0 - rect[1]).max(0.005);
                    state.patch_rect = Some(rect);
                }
                if let Some((fw, fh)) = seq_size {
                    let px = format!("{}×{} of {fw}×{fh} px", (rect[2] * fw as f64).round() as i64, (rect[3] * fh as f64).round() as i64,);
                    let r = ui.label(egui::RichText::new(px).color(t.text_dim));
                    app.auto.add_response("review.patch.rectPx", &r, tl!("Patch rectangle size"));
                }
            }
            None => {
                let r = ui.label(egui::RichText::new(tl!("No rectangle yet: draw one on the Program monitor or use a preset.")).color(t.text_dim));
                app.auto.add_response("review.patch.rectNone", &r, tl!("Patch rectangle"));
            }
        }
        ui.horizontal_wrapped(|ui| {
            let arm = ui.selectable_label(state.patch_armed, tl!("Draw rectangle"));
            app.auto.add_response("review.patch.arm", &arm, tl!("Draw rectangle on the Program monitor"));
            if arm.clicked() {
                state.patch_armed = !state.patch_armed;
            }
            let full = ui.button(tl!("Full frame"));
            app.auto.add_response("review.patch.full", &full, tl!("Full frame rectangle"));
            if full.clicked() {
                state.patch_rect = Some([0.0, 0.0, 1.0, 1.0]);
            }
            let center = ui.button(tl!("Center half"));
            app.auto.add_response("review.patch.center", &center, tl!("Center half rectangle"));
            if center.clicked() {
                state.patch_rect = Some([0.25, 0.25, 0.5, 0.5]);
            }
            let clear = ui.add_enabled(state.patch_rect.is_some(), egui::Button::new(tl!("Clear")));
            app.auto.add_response("review.patch.clear", &clear, tl!("Clear rectangle"));
            if clear.clicked() {
                state.patch_rect = None;
            }
        });
        let can_export = state.detail.is_some() && seq_size.is_some() && state.patch_rect.is_some() && span.is_some();
        ui.horizontal_wrapped(|ui| {
            let export = ui.add_enabled(can_export, egui::Button::new(tl!("Export frames")));
            app.auto.add_response("review.patch.export", &export, tl!("Export frames and mask"));
            if export.clicked() {
                run_export(app, state, seq_size, span.clone(), "review.patchExport", tl!("Frames"), None);
            }
            let clip = ui.add_enabled(can_export, egui::Button::new(tl!("Export clip range")));
            app.auto.add_response("review.clip.export", &clip, tl!("Export the span as a clip for an external edit"));
            let mut export_audio = state.patch_export_audio.unwrap_or(true);
            let c = ui.checkbox(&mut export_audio, tl!("Audio"));
            app.auto.add_response("review.clip.exportAudio", &c, tl!("Audio (export clip range with audio)"));
            state.patch_export_audio = Some(export_audio);
            if clip.clicked() {
                run_export(app, state, seq_size, span.clone(), "review.clipExport", tl!("Clip"), Some(export_audio));
            }
        });
        let jobs = state.patch_jobs.clone();
        for job in &jobs {
            let Some(id) = job["job"].as_str() else { continue };
            let rect = &job["rect"];
            let secs = |key: &str| job[key].as_i64().unwrap_or(0) as f64 / filmcraft_time::TICKS_PER_SECOND as f64;
            let kind = job["kind"].as_str().unwrap_or("patch");
            let text = format!(
                "{kind} {id} · {:.1}–{:.1}s · {}×{}",
                secs("startTick"),
                secs("endTick"),
                rect["w"].as_i64().unwrap_or(0),
                rect["h"].as_i64().unwrap_or(0),
            );
            let imported = job["resultFile"].as_str().map(str::to_string);
            ui.horizontal_wrapped(|ui| {
                let r = ui.label(&text);
                app.auto.add_response(&format!("review.patch.row.{id}"), &r, tl!("Patch job"));
                if kind == "clip" {
                    let c = ui.checkbox(&mut state.patch_audio, tl!("Audio"));
                    app.auto.add_response(&format!("review.patch.audio.{id}"), &c, tl!("Bring the result's audio back on a new track"));
                }
                let cut = state.cut_path.trim().to_string();
                let job_id = id.to_string();
                let audio = state.patch_audio;
                let b = ui.button(if imported.is_some() { tl!("Change result…") } else { tl!("Import result…") });
                app.auto.add_response(
                    &format!("review.patch.apply.{id}"),
                    &b,
                    if imported.is_some() { tl!("Change patch result") } else { tl!("Import patch result") },
                );
                if b.clicked() {
                    app.pick_ui(
                        crate::native_dialogs::FileDialog::open_file(tl!("Patch result"), &["png", "jpg", "jpeg", "tiff", "bmp", "mp4", "mov", "mkv", "webm"]),
                        move |app, paths| {
                            let Some(path) = paths.into_iter().next() else { return };
                            let mut state = std::mem::take(&mut app.ui.review_panel);
                            match app.session.execute("review.patchApply", json!({"cutDir": cut, "job": job_id, "path": path, "audio": audio})) {
                                Ok(_) => {
                                    state.message = tl!("Patch result placed over the main track.").to_string();
                                    refresh_patches(app, &mut state);
                                }
                                Err(e) => state.message = e.to_string(),
                            }
                            app.ui.review_panel = state;
                        },
                    );
                }
                let seek = ui.button(tl!("Skip to annotation"));
                app.auto.add_response(&format!("review.patch.seek.{id}"), &seek, tl!("Skip to annotation"));
                if seek.clicked() {
                    let tick = job["startTick"].as_i64().unwrap_or(0);
                    let ms = i64::try_from(i128::from(tick) * 1_000 / i128::from(filmcraft_time::TICKS_PER_SECOND)).unwrap_or(i64::MAX);
                    crate::panels::review::seek_ms(app, ms);
                }
            });
            // An imported result gets its own row: badge plus Remove, clear of the job line above.
            if let Some(file) = &imported {
                ui.horizontal(|ui| {
                    let r = ui.label(egui::RichText::new(tlf!("Imported: {file}", file = file)).color(t.render_green));
                    app.auto.add_response(&format!("review.patch.imported.{id}"), &r, tl!("Imported patch result"));
                    let remove = ui.button(tl!("Remove result"));
                    app.auto.add_response(&format!("review.patch.remove.{id}"), &remove, tl!("Remove result"));
                    if remove.clicked() {
                        match app.session.execute("review.patchRemove", json!({"cutDir": state.cut_path.trim(), "job": id})) {
                            Ok(_) => {
                                state.message = tl!("Patch result removed.").to_string();
                                refresh_patches(app, state);
                            }
                            Err(e) => state.message = e.to_string(),
                        }
                    }
                });
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PatchGrab {
    Move,
    Tl,
    Tr,
    Bl,
    Br,
    New,
}

#[derive(Clone)]
struct PatchDrag {
    grab: PatchGrab,
    start: egui::Pos2,
    orig: [f64; 4],
}

fn patch_clamp(mut rect: [f64; 4], pic: Rect) -> [f64; 4] {
    let min_w = (8.0 / pic.width().max(1.0) as f64).min(0.05);
    let min_h = (8.0 / pic.height().max(1.0) as f64).min(0.05);
    rect[2] = rect[2].clamp(min_w, 1.0);
    rect[3] = rect[3].clamp(min_h, 1.0);
    rect[0] = rect[0].clamp(0.0, 1.0 - rect[2]);
    rect[1] = rect[1].clamp(0.0, 1.0 - rect[3]);
    rect
}

/// The patch rectangle on the Program picture. Drawn whenever one is set; dragged only while
/// armed (see [`State::patch_armed`]), when the monitor gives it the picture instead of the clip
/// overlays. Coordinates are fractions of the frame, so zoom and pan move with the picture.
pub fn patch_overlay(app: &mut FilmcraftApp, ui: &mut egui::Ui, pic: Rect, frame: (u32, u32)) {
    if frame.0 == 0 || frame.1 == 0 || pic.width() < 1.0 || pic.height() < 1.0 {
        return;
    }
    let t = app.tokens;
    let mut state = std::mem::take(&mut app.ui.review_panel);
    let armed = state.patch_armed && app.ui.tool == crate::state::Tool::Selection;
    let to_screen = |n: [f64; 4]| {
        Rect::from_min_size(pic.min + vec2(n[0] as f32 * pic.width(), n[1] as f32 * pic.height()), vec2(n[2] as f32 * pic.width(), n[3] as f32 * pic.height()))
    };
    let to_norm = |p: egui::Pos2| egui::pos2(((p.x - pic.min.x) / pic.width()).clamp(0.0, 1.0), ((p.y - pic.min.y) / pic.height()).clamp(0.0, 1.0));
    if let Some(rect) = state.patch_rect {
        let screen = to_screen(rect);
        ui.painter().rect_stroke(screen, 0.0, egui::Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
        app.auto.add("review.patch.rect", screen, tl!("Patch rectangle"));
        for (name, corner) in [("tl", screen.min), ("tr", screen.right_top()), ("bl", screen.left_bottom()), ("br", screen.max)] {
            let h = Rect::from_center_size(corner, vec2(9.0, 9.0));
            ui.painter().rect_filled(h, 1.0, t.accent);
            if armed {
                app.auto.add(&format!("review.patch.handle.{name}"), h, tl!("Patch rectangle corner"));
            }
        }
    }
    if armed {
        app.auto.add("review.patch.draw", pic, tl!("Draw patch rectangle"));
        let resp = ui.interact(pic, egui::Id::unique("review-patch"), Sense::click_and_drag());
        let drag_id = egui::Id::unique("review-patch-drag");
        let grab_at = |p: egui::Pos2| -> PatchGrab {
            if let Some(rect) = state.patch_rect {
                let screen = to_screen(rect);
                for (grab, corner) in
                    [(PatchGrab::Tl, screen.min), (PatchGrab::Tr, screen.right_top()), (PatchGrab::Bl, screen.left_bottom()), (PatchGrab::Br, screen.max)]
                {
                    if p.distance(corner) < 12.0 {
                        return grab;
                    }
                }
                if screen.contains(p) {
                    return PatchGrab::Move;
                }
            }
            PatchGrab::New
        };
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(p) = ui.input(|i| i.pointer.press_origin()).or_else(|| resp.interact_pointer_pos())
        {
            let grab = grab_at(p);
            let orig = state.patch_rect.unwrap_or([0.0, 0.0, 0.0, 0.0]);
            ui.data_mut(|d| d.insert_temp(drag_id, PatchDrag { grab, start: to_norm(p), orig }));
        }
        let drag: Option<PatchDrag> = ui.data(|d| d.get_temp(drag_id));
        if let (Some(d), Some(cur)) = (drag, resp.interact_pointer_pos().filter(|_| resp.dragged_by(egui::PointerButton::Primary))) {
            let cur = to_norm(cur);
            let (sx, sy) = (f64::from(d.start.x), f64::from(d.start.y));
            let (cx, cy) = (f64::from(cur.x), f64::from(cur.y));
            let (ox, oy, ow, oh) = (d.orig[0], d.orig[1], d.orig[2], d.orig[3]);
            let rect = match d.grab {
                PatchGrab::New => patch_clamp([sx.min(cx), sy.min(cy), (cx - sx).abs(), (cy - sy).abs()], pic),
                PatchGrab::Move => patch_clamp([ox + (cx - sx), oy + (cy - sy), ow, oh], pic),
                PatchGrab::Tl => patch_clamp([cx.min(ox + ow), cy.min(oy + oh), (ox + ow - cx).abs(), (oy + oh - cy).abs()], pic),
                PatchGrab::Tr => patch_clamp([ox.min(cx), cy.min(oy + oh), (cx - ox).abs(), (oy + oh - cy).abs()], pic),
                PatchGrab::Bl => patch_clamp([cx.min(ox + ow), oy.min(cy), (ox + ow - cx).abs(), (cy - oy).abs()], pic),
                PatchGrab::Br => patch_clamp([ox.min(cx), oy.min(cy), (cx - ox).abs(), (cy - oy).abs()], pic),
            };
            state.patch_rect = Some(rect);
        }
        if resp.drag_stopped() {
            ui.data_mut(|d| d.remove::<PatchDrag>(drag_id));
        }
    }
    app.ui.review_panel = state;
}

/// Read the cut's patch jobs through the command, so the CLI and control channel list the same
/// jobs as the panel.
pub(crate) fn refresh_patches(app: &mut FilmcraftApp, state: &mut State) {
    match app.session.execute("review.patches", json!({"cutDir": state.cut_path.trim()})) {
        Ok(v) => state.patch_jobs = v.get("patches").and_then(Value::as_array).cloned().unwrap_or_default(),
        Err(e) => state.message = e.to_string(),
    }
}

/// `review.newAnnotation` (the New annotation button's command form, bound to Cmd/Ctrl+Shift+N):
/// make one annotation from the panel's chosen topic when a cut and its sequence are open.
pub(crate) fn create_from_command(app: &mut FilmcraftApp) -> Result<Value, String> {
    let mut state = std::mem::take(&mut app.ui.review_panel);
    let ready = state.detail.is_some() && app.session.active_sequence().is_some() && afif_taxonomy::exists(&state.new_topic);
    if ready {
        create_annotation(app, &mut state);
    }
    app.ui.review_panel = state;
    if ready {
        Ok(json!({"created": true}))
    } else {
        Err("New annotation needs an open cut with its sequence and a chosen topic in the Review panel.".to_string())
    }
}

/// Does this annotation's hit evidence come from a segment / timing-untrusted machine span? Those
/// spans were never safe to mute, so the editing surface must say so.
fn untrusted_evidence(state: &State, a: &Value) -> bool {
    let Some(refs) = a.get("evidence").and_then(Value::as_array) else { return false };
    let Some(detail) = state.detail.as_ref() else { return false };
    [&detail.hits, &detail.visual_hits].iter().filter_map(|l| l.as_ref()).any(|layer| {
        layer.groups.iter().any(|g| {
            let Some(id) = g.id.as_deref() else { return false };
            refs.iter().filter_map(Value::as_str).any(|r| r.strip_prefix("hit:").unwrap_or(r) == id)
                && (g.timing.as_deref() == Some("segment") || g.timing_untrusted)
        })
    })
}

/// The annotations already in the cut's Warnwatch file, drawn under the suggestion list.
/// A derived scene: the transitive closure of strictly overlapping annotation spans. No scene id is
/// stored; clustering is temporal, as Warnwatch's F1 decision requires.
#[derive(Clone, Debug)]
struct SceneGroup {
    start_ms: i64,
    end_ms: i64,
    ids: Vec<String>,
}

fn scenes(annotations: &[Value]) -> Vec<SceneGroup> {
    let spans: Vec<Span> = annotations.iter().filter_map(|a| serde_json::from_value::<Annotation>(a.clone()).ok()).map(|a| Span::from_annotation(&a)).collect();
    clusters(&spans)
        .into_iter()
        .map(|c| SceneGroup {
            start_ms: c.iter().map(|s| s.start_ms).min().unwrap_or(0),
            end_ms: c.iter().map(|s| s.end_ms).max().unwrap_or(0),
            ids: c.into_iter().map(|s| s.id).collect(),
        })
        .collect()
}

fn annotation_list(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    let t = app.tokens;
    ui.separator();
    ui.label(tlf!("Annotations ({n})", n = state.annotations.len()));
    let groups = scenes(&state.annotations);
    if groups.is_empty() {
        ui.label(tl!("No annotations yet."));
    }
    for (scene_index, group) in groups.iter().enumerate() {
        let header = tlf!("Scene · {n} annotations · {span}", n = group.ids.len(), span = span_text(Some(group.start_ms), Some(group.end_ms)),);
        let r = ui.label(egui::RichText::new(header).color(t.accent));
        app.auto.add_response(&format!("review.scene.{scene_index}"), &r, tl!("Scene"));
        // Newest first: the annotation just made is visible without scrolling.
        for id in group.ids.iter().rev() {
            let Some(a) = state.annotations.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(id.as_str())).cloned() else {
                continue;
            };
            let slug = a.get("topic").and_then(|v| v.get("slug")).and_then(Value::as_str).unwrap_or("?");
            let status = a.get("state").and_then(Value::as_str).unwrap_or("?");
            let span = a.get("span_ms").and_then(Value::as_array);
            let start = span.and_then(|s| s.first()).and_then(Value::as_i64);
            let end = span.and_then(|s| s.get(1)).and_then(Value::as_i64);
            let mut text = format!("{} · {} · {status} · {id}", nice(slug), span_text(start, end));
            if untrusted_evidence(state, &a) {
                text.push_str(tl!(" · segment timing (not mute-safe)"));
            }
            let selected = state.selected_annotation.as_deref() == Some(id.as_str());
            let (rect, response) = ui.allocate_exact_size(vec2(ui.clip_rect().width().max(1.0), ROW_HEIGHT), egui::Sense::click());
            if selected || response.hovered() {
                ui.painter().rect_filled(rect, 3.0, if selected { t.row_selected } else { t.hover });
            }
            ui.painter().text(rect.min + vec2(4.0, 6.0), Align2::LEFT_TOP, &text, crate::theme::Tokens::ui(11.0), t.text);
            app.auto.add_response(&format!("review.annotation.{id}"), &response, slug);
            // The row's right edge carries Warnwatch's play-at button: jump straight into the
            // Export Player at this annotation instead of only seeking the Edit playhead.
            let btn_rect = Rect::from_min_size(rect.min + vec2(rect.width() - 32.0, (ROW_HEIGHT - 24.0) / 2.0), vec2(24.0, 24.0));
            let btn = ui
                .interact(btn_rect, egui::Id::unique(("review-annotation-player", id.as_str())), Sense::click())
                .on_hover_text(tl!("Open in Player at this annotation"));
            crate::icons::paint(ui.painter(), btn_rect.shrink(3.0), crate::icons::Icon::PlayAt, if btn.hovered() { t.text } else { t.text_dim });
            app.auto.add_response(&format!("review.annotation.{id}.openPlayer"), &btn, tl!("Open in Player at this annotation"));
            if btn.clicked() {
                select_annotation(state, id);
                open_player_at(app, start.unwrap_or(0));
            } else if response.clicked() {
                select_annotation(state, id);
                if let Some(ms) = start {
                    seek_ms(app, ms);
                }
            }
        }
    }
}

/// Validator and export controls. Validation is a read; the export writes only classification.json.
fn export_section(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    egui::CollapsingHeader::new(tl!("Export")).default_open(true).show(ui, |ui| {
        let toggle = ui.checkbox(&mut state.include_unvalidated, tl!("Include unvalidated"));
        app.auto.add_response("review.export.includeUnvalidated", &toggle, tl!("Include unvalidated"));
        let check = ui.add(egui::Button::new(tl!("Check")));
        app.auto.add_response("review.export.check", &check, tl!("Check"));
        if check.clicked() {
            let params = json!({"cutDir": state.cut_path.trim(), "includeUnvalidated": state.include_unvalidated});
            match app.session.execute("review.validate", params) {
                Ok(v) => state.export_issues = v.get("issues").and_then(Value::as_array).cloned().unwrap_or_default(),
                Err(e) => state.message = e.to_string(),
            }
        }
        let run = ui.add(egui::Button::new(tl!("Export classification.json")));
        app.auto.add_response("review.export.run", &run, tl!("Export classification.json"));
        if run.clicked() {
            let params = json!({
                "cutDir": state.cut_path.trim(),
                "includeUnvalidated": state.include_unvalidated,
            });
            match app.session.execute("review.exportClassification", params) {
                Ok(v) => {
                    state.export_issues = v.get("issues").and_then(Value::as_array).cloned().unwrap_or_default();
                    state.message = tlf!("Exported {n} events.", n = v.get("exported").and_then(Value::as_u64).unwrap_or(0)).to_string();
                }
                Err(e) => state.message = e.to_string(),
            }
        }
        let issues = state.export_issues.clone();
        for (index, issue) in issues.iter().enumerate() {
            let t = app.tokens;
            let error = issue.get("severity").and_then(Value::as_str) == Some("error");
            let message = issue.get("message").and_then(Value::as_str).unwrap_or("");
            let code = issue.get("code").and_then(Value::as_str).unwrap_or("");
            let text = format!("{code}: {message}");
            let (rect, response) = ui.allocate_exact_size(vec2(ui.clip_rect().width().max(1.0), ROW_HEIGHT), egui::Sense::click());
            ui.painter().text(
                rect.min + vec2(4.0, 6.0),
                Align2::LEFT_TOP,
                &text,
                crate::theme::Tokens::ui(11.0),
                if error { t.danger } else { t.render_yellow },
            );
            app.auto.add_response(&format!("review.export.issue.{index}"), &response, code);
            if response.clicked()
                && let Some(id) = issue.get("annotationId").and_then(Value::as_str)
            {
                select_annotation(state, id);
            }
        }
    });
}

fn run_annotation_command(app: &mut FilmcraftApp, state: &mut State, command: &str, mut params: Value) {
    params["cutDir"] = json!(state.cut_path.trim());
    match app.session.execute(command, params) {
        Ok(_) => refresh_annotations(app, state),
        Err(e) => state.message = e.to_string(),
    }
}

/// The inspector for the selected annotation. Every control is a registered command with its own
/// automation id; the gate is the store's patch validation, never this widget.
fn inspector(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    let Some(id) = state.selected_annotation.clone() else { return };
    let ann = state.annotations.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(id.as_str())).cloned();
    let Some(ann) = ann else { return };
    let t = app.tokens;
    let slug = ann.get("topic").and_then(|v| v.get("slug")).and_then(Value::as_str).unwrap_or("");
    let tier = ann.get("topic").and_then(|v| v.get("tier")).and_then(Value::as_u64).unwrap_or(1);
    let status = ann.get("state").and_then(Value::as_str).unwrap_or("draft").to_string();
    let locale = state.detail.as_ref().and_then(|d| d.summary.language.as_deref()).unwrap_or("en").to_string();

    let reveal = state.inspector_focus;
    let header = egui::CollapsingHeader::new(tl!("Inspector")).default_open(true).show(ui, |ui| {
        ui.label(egui::RichText::new(&id).color(t.text_dim));
        ui.horizontal(|ui| {
            for (value, label) in [("validated", "Validate"), ("disputed", "Dispute"), ("draft", "Draft")] {
                let r = ui.add_enabled(status != value, egui::Button::new(label));
                app.auto.add_response(&format!("review.state.{value}"), &r, label);
                if r.clicked() {
                    run_annotation_command(app, state, "review.setState", json!({"id": id, "state": value}));
                }
            }
        });

        let mut next_slug = slug.to_string();
        let before = next_slug.clone();
        let menu = ui.menu_button(lane_label(slug), |ui| topic_menu_items(&mut app.auto, ui, t.text_dim, |topic| next_slug = topic.slug.to_string()));
        app.auto.add_response("review.inspector.topic", &menu.response, tl!("Topic"));
        if next_slug != before {
            run_annotation_command(app, state, "review.updateAnnotation", json!({"id": id, "topic": next_slug, "locale": locale}));
        }
        ui.horizontal(|ui| {
            ui.label(format!("{} · tier {tier}", lane_label(slug)));
            for v in 1..=4_u64 {
                let visible = format!("t{v}");
                let r = ui.add_enabled(tier != v, egui::Button::new(&visible));
                let label = tlf!("t{v} — set tier {v}", v = v);
                app.auto.add_response(&format!("review.inspector.tier.{v}"), &r, &label);
                if r.clicked() {
                    run_annotation_command(app, state, "review.updateAnnotation", json!({"id": id, "tier": v, "locale": locale}));
                }
            }
        });
        let siblings: Vec<(String, String)> = scenes(&state.annotations)
            .into_iter()
            .find(|g| g.ids.iter().any(|s| s == &id))
            .map(|g| {
                g.ids
                    .into_iter()
                    .filter(|s| s != &id)
                    .map(|sid| {
                        let label = state
                            .annotations
                            .iter()
                            .find(|a| a.get("id").and_then(Value::as_str) == Some(sid.as_str()))
                            .and_then(|a| a.get("topic").and_then(|t| t.get("slug")).and_then(Value::as_str))
                            .map(nice)
                            .unwrap_or_else(|| sid.clone());
                        (sid, label)
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !siblings.is_empty() {
            ui.label(tl!("Also in this scene"));
            ui.horizontal_wrapped(|ui| {
                for (sid, label) in siblings {
                    let r = ui.add(egui::Button::new(&label));
                    app.auto.add_response(&format!("review.sibling.{sid}"), &r, &label);
                    if r.clicked() {
                        select_annotation(state, &sid);
                    }
                }
            });
        }

        for (loc, buffer) in [("en", &mut state.inspector_description_en), ("fr", &mut state.inspector_description_fr)] {
            let chars = buffer.chars().count();
            let response = ui.add(
                egui::TextEdit::singleline(buffer)
                    .id(egui::Id::unique(format!("review.inspector.description.{loc}")))
                    .hint_text(tlf!("Description ({loc})", loc = loc))
                    .desired_width((ui.clip_rect().width() - 16.0).max(40.0)),
            );
            app.auto.add_response(&format!("review.inspector.description.{loc}"), &response, tl!("Description"));
            ui.label(egui::RichText::new(tlf!("{n}/140", n = chars)).color(if chars > 140 { t.danger } else { t.text_dim }));
        }
        for (loc, buffer) in [("en", &mut state.inspector_detail_en), ("fr", &mut state.inspector_detail_fr)] {
            let response = ui
                .add(egui::TextEdit::singleline(buffer).hint_text(tlf!("Detail ({loc})", loc = loc)).desired_width((ui.clip_rect().width() - 16.0).max(40.0)));
            app.auto.add_response(&format!("review.inspector.detail.{loc}"), &response, tl!("Detail"));
        }
        let save = ui.add(egui::Button::new(tl!("Save annotation text")));
        app.auto.add_response("review.inspector.save", &save, tl!("Save annotation text"));
        if save.clicked() {
            let old_desc = |loc: &str| ann.get("description").and_then(|m| m.get(loc)).and_then(Value::as_str).unwrap_or_default().to_string();
            let old_detail = |loc: &str| ann.get("detail").and_then(|m| m.get(loc)).and_then(Value::as_str).unwrap_or_default().to_string();
            let mut params = json!({"id": id, "locale": locale, "tags": state.inspector_tags,
                "modality": state.inspector_modality, "modality_override": state.inspector_override});
            for (loc, text) in [("en", &state.inspector_description_en), ("fr", &state.inspector_description_fr)] {
                if *text != old_desc(loc) {
                    params[format!("description_{loc}")] = json!(text);
                }
            }
            for (loc, text) in [("en", &state.inspector_detail_en), ("fr", &state.inspector_detail_fr)] {
                if *text != old_detail(loc) {
                    params[format!("detail_{loc}")] = json!(text);
                }
            }
            run_annotation_command(app, state, "review.updateAnnotation", params);
        }

        ui.label(tl!("Tags (closed list, at most three)"));
        ui.horizontal_wrapped(|ui| {
            for tag in afif_taxonomy::tags_for(slug) {
                let on = state.inspector_tags.iter().any(|x| x == tag);
                let r = ui.selectable_label(on, tag);
                app.auto.add_response(&format!("review.inspector.tag.{tag}"), &r, tag);
                if r.clicked() {
                    state.inspector_tags.retain(|x| x != tag);
                    if !on && state.inspector_tags.len() < 3 {
                        state.inspector_tags.push(tag.to_string());
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            for mode in ["audio", "visual", "both"] {
                let on = state.inspector_override && state.inspector_modality == mode;
                let r = ui.selectable_label(on, mode);
                app.auto.add_response(&format!("review.inspector.modality.{mode}"), &r, mode);
                if r.clicked() {
                    state.inspector_override = true;
                    state.inspector_modality = mode.to_string();
                }
            }
            let r = ui.add(egui::Button::new(tl!("Derived")));
            app.auto.add_response("review.inspector.modality.derived", &r, tl!("Derived"));
            if r.clicked() {
                state.inspector_override = false;
            }
        });

        for issue in &state.issues {
            let issue_id = issue.get("annotationId").and_then(Value::as_str);
            if issue_id != Some(id.as_str()) && issue_id.is_some() {
                continue;
            }
            if let Some(message) = issue.get("message").and_then(Value::as_str) {
                ui.colored_label(if issue.get("severity").and_then(Value::as_str) == Some("error") { t.danger } else { t.render_yellow }, message);
            }
        }

        let delete = ui.add(egui::Button::new(tl!("Delete annotation")));
        app.auto.add_response("review.inspector.delete", &delete, tl!("Delete annotation"));
        if delete.clicked() {
            run_annotation_command(app, state, "review.deleteAnnotation", json!({"id": id}));
            state.selected_annotation = None;
        }
    });
    if reveal {
        header.header_response.scroll_to_me(Some(egui::Align::Center));
        state.inspector_focus = false;
    }
}

/// Send edited profile rules to the engine (`review.profileSet` clears any stored plan), then
/// re-apply when the toggle is on and rebuild what the panel shows.
fn apply_profile_changed(app: &mut FilmcraftApp, state: &mut State) {
    let Some(profile) = state.apply_profile.clone() else { return };
    match app.session.execute("review.profileSet", json!({"profile": profile})) {
        Ok(_) => {
            state.apply_fingerprint.clear();
            if state.apply_on {
                let _ = app.session.execute("review.setApply", json!({"cutDir": state.cut_path.trim(), "on": true}));
            }
            refresh_apply(app, state);
        }
        Err(e) => state.message = e.to_string(),
    }
}

/// The Apply edits and cuts section: the profile, the plan it resolves to, and the playback
/// toggle. Playback jumps cuts and silences mutes (`advance_playback`); patch ranges are listed
/// but play through their timeline clips.
fn apply_section(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State) {
    refresh_apply(app, state);
    let t = app.tokens;
    egui::CollapsingHeader::new(tl!("Apply edits and cuts")).default_open(true).show(ui, |ui| {
        let toggle = ui.selectable_label(state.apply_on, tl!("Apply during playback"));
        app.auto.add_response("review.apply.toggle", &toggle, tl!("Apply edits and cuts during playback"));
        if toggle.clicked() {
            let on = !state.apply_on;
            match app.session.execute("review.setApply", json!({"cutDir": state.cut_path.trim(), "on": on})) {
                Ok(_) => state.apply_on = on,
                Err(e) => state.message = e.to_string(),
            }
        }
        if let Some(plan) = state.apply_plan.clone() {
            let secs = |ms: i64| ms as f64 / 1000.0;
            let summary = tlf!(
                "{cuts} cuts ({removed}s removed) · {mutes} mutes ({muted}s) · {patches} patches",
                cuts = plan["skips"].as_array().map_or(0, Vec::len),
                removed = format!("{:.1}", secs(plan["removedMs"].as_i64().unwrap_or(0))),
                mutes = plan["mutes"].as_array().map_or(0, Vec::len),
                muted = format!("{:.1}", secs(plan["mutedMs"].as_i64().unwrap_or(0))),
                patches = plan["patches"].as_array().map_or(0, Vec::len),
            )
            .to_string();
            let r = ui.label(&summary);
            app.auto.add_response("review.apply.summary", &r, tl!("Apply plan summary"));
            let edits = plan["edits"].as_array().cloned().unwrap_or_default();
            if edits.is_empty() {
                let r = ui.label(egui::RichText::new(tl!("Nothing to skip or mute under this profile.")).color(t.text_dim));
                app.auto.add_response("review.apply.empty", &r, tl!("Apply plan"));
            } else {
                let height = (edits.len().min(8) as f32 * ROW_HEIGHT).max(ROW_HEIGHT) + 4.0;
                egui::ScrollArea::vertical().id_salt("review.apply.edits").auto_shrink([false, false]).max_height(height).show(ui, |ui| {
                    for (index, e) in edits.iter().enumerate() {
                        let action = e["action"].as_str().unwrap_or("");
                        let color = match action {
                            "skip" => t.danger,
                            "mute" => t.render_yellow,
                            _ => t.accent,
                        };
                        let mut text =
                            format!("{action} · {} · {}", nice(e["topic"].as_str().unwrap_or("")), span_text(e["startMs"].as_i64(), e["endMs"].as_i64()),);
                        if let Some(fallback) = e["fallback"].as_str() {
                            text.push_str(&format!(" · {fallback}"));
                        }
                        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
                        if response.hovered() {
                            ui.painter().rect_filled(rect, 3.0, t.hover);
                        }
                        ui.painter().rect_filled(Rect::from_min_size(rect.min + vec2(4.0, 6.0), vec2(4.0, 30.0)), 2.0, color);
                        ui.painter().text(rect.min + vec2(16.0, 12.0), Align2::LEFT_CENTER, &text, crate::theme::Tokens::ui(12.0), t.text);
                        app.auto.add_response(&format!("review.apply.row.{index}"), &response, &text);
                        if response.clicked()
                            && let Some(id) = e["annotationId"].as_str()
                        {
                            select_annotation(state, id);
                            if let Some(ms) = e["startMs"].as_i64() {
                                seek_ms(app, ms);
                            }
                        }
                    }
                });
            }
        }
        // The profile rules. Editing one sends the whole profile back through the command.
        let profile = state.apply_profile.clone();
        if let Some(profile) = profile {
            let name = profile["name"].as_str().unwrap_or("custom");
            let r = ui.label(tlf!("Profile: {name}", name = name));
            app.auto.add_response("review.apply.profile", &r, tl!("Player profile"));
            let mut rules: Vec<Value> = profile["rules"].as_array().cloned().unwrap_or_default();
            let mut dirty = false;
            let mut remove: Option<usize> = None;
            let mut add_topic: Option<String> = None;
            if !rules.is_empty() {
                let height = (rules.len().min(6) as f32 * 26.0) + 4.0;
                egui::ScrollArea::vertical().id_salt("review.apply.rules").auto_shrink([false, false]).max_height(height).show(ui, |ui| {
                    for (i, rule) in rules.iter_mut().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            let topic = rule["topic"].as_str().unwrap_or("").to_string();
                            let r = ui.label(&topic);
                            app.auto.add_response(&format!("review.apply.rule.{i}.topic"), &r, &topic);
                            let mut sev = rule["min_severity"].as_u64().unwrap_or(1) as i64;
                            let v = ui.add(egui::DragValue::new(&mut sev).range(1..=4).prefix("≥"));
                            app.auto.add_response(&format!("review.apply.rule.{i}.severity"), &v, tl!("Minimum severity"));
                            if v.changed() {
                                rule["min_severity"] = json!(sev);
                                dirty = true;
                            }
                            let kind = rule["rule"].as_str().unwrap_or("warn").to_string();
                            let cycle = ui.button(&kind);
                            app.auto.add_response(&format!("review.apply.rule.{i}.kind"), &cycle, tl!("When the rule applies"));
                            if cycle.clicked() {
                                rule["rule"] = json!(match kind.as_str() {
                                    "warn" => "always",
                                    "always" => "ignore",
                                    _ => "warn",
                                });
                                dirty = true;
                            }
                            let action = rule["action"].as_str().unwrap_or("mute").to_string();
                            let mut chosen: Option<String> = None;
                            let menu = ui.menu_button(&action, |ui| {
                                for a in ["skip", "mute", "patch", "blur", "none"] {
                                    if ui.button(a).clicked() {
                                        chosen = Some(a.to_string());
                                        ui.close();
                                    }
                                }
                            });
                            app.auto.add_response(&format!("review.apply.rule.{i}.action"), &menu.response, tl!("Action"));
                            if let Some(a) = chosen {
                                rule["action"] = json!(a);
                                dirty = true;
                            }
                            let del = ui.button("×");
                            app.auto.add_response(&format!("review.apply.rule.{i}.delete"), &del, tl!("Delete rule"));
                            if del.clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                });
            }
            if let Some(i) = remove {
                rules.remove(i);
                dirty = true;
            }
            let mut chosen_topic: Option<String> = None;
            let add =
                ui.menu_button(tl!("Add rule"), |ui| topic_menu_items(&mut app.auto, ui, t.text_dim, |topic| chosen_topic = Some(topic.slug.to_string())));
            app.auto.add_response("review.apply.rule.add", &add.response, tl!("Add profile rule"));
            if let Some(slug) = chosen_topic {
                add_topic = Some(slug);
            }
            if let Some(slug) = add_topic {
                rules.push(json!({"topic": slug, "rule": "warn", "min_severity": 1, "action": "mute"}));
                dirty = true;
            }
            if dirty {
                state.apply_profile = Some(json!({"name": name, "rules": rules}));
                apply_profile_changed(app, state);
            }
        }
    });
}

fn lane_label(slug: &str) -> String {
    let label = slug.rsplit('.').next().unwrap_or(slug).replace('_', " ");
    let mut chars = label.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

fn tab_bar(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State, detail: &CutDetail) {
    ui.horizontal(|ui| {
        for (tab, label) in [(Tab::Events, "Events"), (Tab::Hits, "Hits"), (Tab::Visual, "Visual")] {
            let r = ui.selectable_label(state.tab == tab, format!("{label} ({})", count(detail, tab)));
            app.auto.add_response(&format!("review.tab.{label}"), &r, label);
            if r.clicked() {
                state.tab = tab;
                state.selected = None;
            }
        }
        let r = ui.add_enabled(detail.preview.proxy.is_some(), egui::Button::new("Load video"));
        app.auto.add_response("review.loadVideo", &r, "Load the preview video into a sequence");
        if r.clicked() {
            open_video(app, state, detail);
        }
        let label = tl!("All topic lanes");
        let r = ui.selectable_label(state.show_all_lanes, label);
        app.auto.add_response("review.allLanes", &r, label);
        if r.clicked() {
            state.show_all_lanes = !state.show_all_lanes;
            state.lane_scroll = 0.0;
        }
    });
}

fn list(app: &mut FilmcraftApp, ui: &mut egui::Ui, state: &mut State, rows: &[Row]) {
    if rows.is_empty() {
        ui.label("Nothing in this layer.");
        return;
    }
    let t = app.tokens;
    let tab = state.tab;
    // Keep the list bounded so the annotations below it stay visible in a docked panel.
    let height = (rows.len().min(8) as f32 * ROW_HEIGHT).max(ROW_HEIGHT) + 4.0;
    egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(height).show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
        for index in range {
            let Some(row) = rows.get(index) else { continue };
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
            let selected = state.selected == Some(index) || row.hit_ref.as_deref().is_some_and(|r| Some(r) == state.selected_hit.as_deref());
            if selected || response.hovered() {
                ui.painter().rect_filled(rect, 3.0, if selected { t.row_selected } else { t.hover });
            }
            let painter = ui.painter().with_clip_rect(rect);
            painter.rect_filled(Rect::from_min_size(rect.min + vec2(4.0, 6.0), vec2(4.0, 30.0)), 2.0, row.color);
            painter.text(rect.min + vec2(16.0, 12.0), Align2::LEFT_CENTER, &row.title, crate::theme::Tokens::ui(12.0), t.text);
            painter.text(rect.min + vec2(16.0, 29.0), Align2::LEFT_CENTER, &row.detail, crate::theme::Tokens::mono(11.0), t.hot_text);
            app.auto.add_response(&format!("review.row.{tab:?}.{index}"), &response, &row.title);
            if response.clicked() {
                state.selected = Some(index);
                state.selected_annotation = None;
                state.selected_hit = row.hit_ref.clone();
                if let Some(ms) = row.start_ms {
                    seek_ms(app, ms);
                }
            }
        }
    });
}

fn summary_line(d: &CutDetail) -> String {
    let lang = d.summary.language.as_deref().unwrap_or("?");
    let derived = match &d.summary.derived {
        DerivedState::Verified => "verified",
        DerivedState::Absent => "no derived files",
        DerivedState::Incomplete(_) => "NOT verified",
    };
    format!("{} · {lang} · derived {derived} · {} hit groups · {} events", d.summary.id, d.summary.hits_count, d.summary.events_count)
}

fn count(d: &CutDetail, tab: Tab) -> usize {
    match tab {
        Tab::Events => d.events.as_ref().map_or(0, |l| l.events.len()),
        Tab::Hits => d.hits.as_ref().map_or(0, |l| l.groups.len()),
        Tab::Visual => d.visual_hits.as_ref().map_or(0, |l| l.groups.len()),
    }
}

fn rows(d: &CutDetail, tab: Tab) -> Vec<Row> {
    let mut rows: Vec<Row> = match tab {
        Tab::Events => d.events.iter().flat_map(|l| l.events.iter()).map(event_row).collect(),
        Tab::Hits => d.hits.iter().flat_map(|l| l.groups.iter()).map(hit_row).collect(),
        Tab::Visual => d.visual_hits.iter().flat_map(|l| l.groups.iter()).map(visual_row).collect(),
    };
    rows.sort_by_key(|r| r.start_ms.unwrap_or(i64::MAX));
    rows
}

/// The list row a hit id belongs to, in the tab that lists its layer, so a click on a hit lane span
/// can select the row as well and Make annotation stays one click away.
pub(crate) fn hit_row_index(d: Option<&CutDetail>, tab: Tab, hit_ref: &str) -> Option<usize> {
    let d = d?;
    rows(d, tab).into_iter().position(|r| r.hit_ref.as_deref() == Some(hit_ref))
}

fn event_row(e: &Event) -> Row {
    let topic = e.topic.as_deref().map_or_else(|| "Event".to_string(), nice);
    let severity = e.severity.map_or_else(String::new, |s| format!(" · severity {s}"));
    Row {
        start_ms: e.start_ms,
        end_ms: e.end_ms,
        // Events are a summary layer: evidence links hit groups, never events.
        hit_ref: None,
        topic: e.topic.clone(),
        tier: e.severity,
        count: e.count,
        color: tier_color(e.severity),
        title: format!("{topic}{severity}"),
        detail: format!("{}  {}", span_text(e.start_ms, e.end_ms), e.description.as_deref().unwrap_or_default()),
    }
}

fn hit_row(g: &HitGroup) -> Row {
    let category = g.category.as_deref().map_or_else(|| "Hit".to_string(), nice);
    let tier = g.tier.map_or_else(String::new, |t| format!(" · tier {t}"));
    let status = g.status.as_deref().map_or_else(String::new, |s| format!(" · {s}"));
    // The transcript line of the first ASR run. A restricted group carries the mask here, never its text.
    let text = g.text.values().next().map_or("", String::as_str);
    Row {
        start_ms: g.start_ms,
        end_ms: g.end_ms,
        hit_ref: g.id.clone(),
        topic: g.category.clone(),
        tier: g.tier,
        count: g.count,
        color: tier_color(g.tier),
        title: format!("{category}{tier}{status}"),
        detail: format!("{}  {text}", span_text(g.start_ms, g.end_ms)),
    }
}

fn visual_row(g: &HitGroup) -> Row {
    let category = g.category.as_deref().map_or_else(|| "Visual hit".to_string(), nice);
    let tier = g.tier.map_or_else(String::new, |t| format!(" · tier {t}"));
    let score = g.score.map_or_else(String::new, |s| format!(" · {s:.2}"));
    let label = g.label.as_deref().unwrap_or_default();
    Row {
        start_ms: g.start_ms,
        end_ms: g.end_ms,
        hit_ref: g.id.clone(),
        topic: g.category.clone(),
        tier: g.tier,
        count: None,
        color: Color32::from_rgb(110, 140, 200),
        title: format!("{category}{tier}{score}"),
        detail: format!("{}  {label}", span_text(g.start_ms, g.end_ms)),
    }
}

fn span_text(start: Option<i64>, end: Option<i64>) -> String {
    match (start, end) {
        (Some(s), Some(e)) => format!("{}–{}", afif_time::format_timecode_ms(s), afif_time::format_timecode_ms(e)),
        (Some(s), None) => afif_time::format_timecode_ms(s),
        _ => "no time".to_string(),
    }
}

fn tier_color(tier: Option<u8>) -> Color32 {
    match tier {
        Some(1) => Color32::from_rgb(120, 170, 120),
        Some(2) => Color32::from_rgb(200, 180, 80),
        Some(3) => Color32::from_rgb(220, 130, 60),
        Some(4) => Color32::from_rgb(210, 70, 70),
        _ => Color32::from_rgb(130, 130, 130),
    }
}

/// `language.slurs_hate` → `Slurs hate`.
fn nice(id: &str) -> String {
    let last = id.rsplit('.').next().unwrap_or(id).replace('_', " ");
    let mut chars = last.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::{frame_for_ms, nice, proposed_span, scenes, span_text, tier_color};
    use egui::Color32;
    use filmcraft_time::{FrameRate, Tick};

    #[test]
    fn topic_ids_become_readable_labels() {
        assert_eq!(nice("language.slurs_hate"), "Slurs hate");
        assert_eq!(nice("profanity"), "Profanity");
        assert_eq!(nice(""), "");
    }

    #[test]
    fn a_span_shows_both_ends_or_the_start_alone() {
        assert_eq!(span_text(Some(664_320), Some(664_560)), "0:11:04.320–0:11:04.560");
        assert_eq!(span_text(Some(1_000), None), "0:00:01.000");
        assert_eq!(span_text(None, Some(5)), "no time");
    }

    #[test]
    fn severity_has_a_colour_and_an_unknown_one_is_grey() {
        assert_ne!(tier_color(Some(1)), tier_color(Some(4)));
        assert_eq!(tier_color(None), Color32::from_rgb(130, 130, 130));
    }

    #[test]
    fn a_rounded_millisecond_start_lands_on_its_own_frame() {
        let rate = FrameRate::FPS_23_976;
        let fps = afif_time::Fps::new(24_000, 1_001).expect("24000/1001");
        // Real starts from the S01E04 cut whose millisecond value sits just before the frame boundary.
        for (ms, frame) in [(842_290_i64, 20_195_i64), (2_211_000, 53_011)] {
            assert_eq!(frame_for_ms(rate, ms), Some(frame));
            assert!((fps.frame_to_ms(frame) - ms).abs() <= fps.frame_duration_ms() / 2);
            // The tick seek this replaces floored to the frame before.
            assert_eq!(rate.frame_at(Tick(ms * 254_016_000)), frame - 1);
        }
    }
    #[test]
    fn the_proposed_span_follows_both_marks_with_the_out_frame_included() {
        let rate = FrameRate::FPS_23_976;
        let fps = afif_time::Fps::new(24_000, 1_001).expect("24000/1001");
        let tick = |frame: i64| rate.tick_of(frame);
        let cut_ms = 3_013_260;
        // In frame 240, Out frame 263: 24 frames, the Out frame included.
        assert_eq!(proposed_span(rate, tick(0), Some(tick(240)), Some(tick(263)), cut_ms), Some([fps.frame_to_ms(240), fps.frame_to_ms(264)]));
        // One mark alone is not a range: two seconds from the playhead.
        for (mark_in, mark_out) in [(Some(tick(240)), None), (None, Some(tick(263)))] {
            let [start, end] = proposed_span(rate, tick(480), mark_in, mark_out, cut_ms).expect("a span");
            assert_eq!(start, fps.frame_to_ms(480));
            assert!((end - start - 2_000).abs() <= fps.frame_to_ms(1), "{start}..{end}");
        }
        // Marks past the end of the cut are clamped to its last frame.
        let last = fps.frame_to_ms(fps.ms_to_frame(cut_ms));
        let [start, end] = proposed_span(rate, tick(0), Some(tick(72_000)), Some(tick(90_000)), cut_ms).expect("a span");
        assert_eq!(end, last);
        assert!(start < end);
        // A sequence with no frames has nothing to propose.
        assert_eq!(proposed_span(rate, tick(0), None, None, 0), None);
    }

    #[test]
    fn scenes_cluster_overlapping_annotations_from_a_real_fixture() {
        let text = include_str!("../../../../fixtures/review-fr-s01e04/review/annotations.json");
        let file: serde_json::Value = serde_json::from_str(text).unwrap();
        let mut list = file["annotations"].as_array().unwrap().clone();
        assert_eq!(scenes(&list).len(), 5, "the real fixture has five separate scenes");
        for a in &mut list {
            a["span_ms"] = serde_json::json!([1_000, 3_000]);
        }
        let groups = scenes(&list);
        assert_eq!(groups.len(), 1, "overlapping siblings share one scene");
        assert_eq!(groups[0].ids.len(), 5);
        assert_eq!((groups[0].start_ms, groups[0].end_ms), (1_000, 3_000));
    }
}
