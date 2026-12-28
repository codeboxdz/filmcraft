//! Raw-pointer retime of an annotation handle: Escape restores, a finished drag writes one op.
//! Driven headlessly through the real egui widgets, not through the engine command.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::support::{Drive, Launch, builder, demo_session, driver, f32x4};
use afif_library::load_cut_detail;

driver! {
    Driver;
    fn after_ok(&mut self) { self.frames(2); }
}

impl Driver {
    fn send(&mut self, e: egui::Event) {
        self.harness.input_mut().events.push(e);
        self.frames(1);
    }
    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2, escape: bool) {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.send(egui::Event::PointerMoved(from));
        self.send(button(from, true));
        for k in 1..=8 {
            self.send(egui::Event::PointerMoved(from.lerp(to, k as f32 / 8.0)));
            if escape && k == 4 {
                self.send(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
            }
        }
        self.send(button(to, false));
        self.frames(4);
    }
    fn rect(&mut self, id: &str) -> [f32; 4] {
        f32x4(self.expect_rect(id))
    }
    fn history_ops(&self, dir: &Path) -> usize {
        let history = dir.join("review/history");
        let mut n = 0;
        if let Ok(entries) = std::fs::read_dir(history) {
            for e in entries.flatten() {
                let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                n += text.lines().filter(|line| line.contains("\"create\"") || line.contains("\"update\"") || line.contains("\"delete\"")).count();
            }
        }
        n
    }
}

fn scratch_cut() -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let root = std::env::temp_dir().join(format!("warncraft-retime-ui-{nanos}"));
    let cut = root.join("cut");
    std::fs::create_dir_all(cut.join("review/history")).unwrap();
    // A small span on a visible part of the demo timeline, so a handle is actually drawn.
    let text = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04/review/annotations.json")).unwrap();
    let mut file: afif_model::annotations::AnnotationsFile = serde_json::from_str(&text).unwrap();
    for a in &mut file.annotations {
        a.span_ms = [1_000, 3_000];
    }
    std::fs::write(cut.join("review/annotations.json"), serde_json::to_string_pretty(&file).unwrap()).unwrap();
    cut
}

fn open(d: &mut Driver, cut: &Path) {
    let detail = load_cut_detail(cut);
    let loaded = d.ok("engine.execute", serde_json::json!({"command": "review.annotations", "params": {"cutDir": cut.to_string_lossy()}}));
    let list = loaded["annotations"].as_array().cloned().unwrap_or_default();
    let review = &mut d.harness.state_mut().ui.review_panel;
    review.cut_path = cut.to_string_lossy().to_string();
    review.detail = Some(Arc::new(detail));
    review.annotations = list;
    d.ok("ui.panel.show", serde_json::json!({"panel": "Timeline"}));
    // The Review workspace docks all three review panels front-facing, as users see them.
    d.ok("ui.set", serde_json::json!({"workspace": "Review"}));
    d.frames(12);
}

#[test]
fn escape_cancels_a_handle_drag_and_a_finished_drag_writes_one_op() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let id = "ann_1795695302946_3863175b";
    let r = d.rect(&format!("timeline.review.span.{id}.end"));
    let from = egui::pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    let to = from + egui::vec2(40.0, 0.0);
    let before = std::fs::read(cut.join("review/annotations.json")).unwrap();
    let ops = d.history_ops(&cut);

    d.drag(from, to, true);
    assert_eq!(std::fs::read(cut.join("review/annotations.json")).unwrap(), before, "Escape restored the file");
    assert_eq!(d.history_ops(&cut), ops, "Escape wrote no history");

    d.drag(from, to, false);
    assert_ne!(std::fs::read(cut.join("review/annotations.json")).unwrap(), before, "a finished drag writes");
    assert_eq!(d.history_ops(&cut), ops + 1, "exactly one history op");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

#[test]
fn selecting_a_span_from_timeline_allows_bracket_nudge_without_text_focus() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    const CLICKED: &str = "ann_1795695302946_3863175b";
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{CLICKED}")}));
    d.frames(4);
    let id = d.harness.state().ui.review_panel.selected_annotation.clone().expect("a span click selects an annotation");
    assert!(!d.harness.ctx.text_edit_focused(), "no text edit should be focused after span click");
    let anns = d.harness.state().ui.review_panel.annotations.clone();
    let end_ms_before = anns
        .iter()
        .find(|a| a.get("id").and_then(Value::as_str) == Some(id.as_str()))
        .expect("annotation exists")
        .get("span_ms")
        .and_then(|s| s.get(1))
        .and_then(Value::as_i64)
        .expect("span exists");
    d.ok("ui.key", serde_json::json!({"key": "]" }));
    d.frames(4);
    let anns = d.harness.state().ui.review_panel.annotations.clone();
    let end_ms_after = anns
        .iter()
        .find(|a| a.get("id").and_then(Value::as_str) == Some(id.as_str()))
        .expect("annotation exists")
        .get("span_ms")
        .and_then(|s| s.get(1))
        .and_then(Value::as_i64)
        .expect("span exists");
    let fps = afif_time::Fps::new(24_000, 1_001).unwrap();
    let expected = fps.frame_to_ms(fps.ms_to_frame(end_ms_before) + 1);
    assert_eq!(end_ms_after, expected, "end moved by one snapped frame");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

#[test]
fn clicking_a_handle_and_arrows_nudges_the_edge() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    const CLICKED: &str = "ann_1795695302946_3863175b";
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{CLICKED}.end")}));
    d.frames(4);
    let id = d.harness.state().ui.review_panel.selected_annotation.clone().expect("a handle click selects an annotation");
    assert_eq!(d.harness.state().ui.review_panel.selected_edge.as_deref(), Some("end"), "end edge selected");
    let anns = d.harness.state().ui.review_panel.annotations.clone();
    let end_ms_before = anns
        .iter()
        .find(|a| a.get("id").and_then(Value::as_str) == Some(id.as_str()))
        .expect("annotation exists")
        .get("span_ms")
        .and_then(|s| s.get(1))
        .and_then(Value::as_i64)
        .expect("span exists");
    d.ok("ui.key", serde_json::json!({"key": "ArrowRight"}));
    d.frames(4);
    let anns = d.harness.state().ui.review_panel.annotations.clone();
    let end_ms_after = anns
        .iter()
        .find(|a| a.get("id").and_then(Value::as_str) == Some(id.as_str()))
        .expect("annotation exists")
        .get("span_ms")
        .and_then(|s| s.get(1))
        .and_then(Value::as_i64)
        .expect("span exists");
    let fps = afif_time::Fps::new(24_000, 1_001).unwrap();
    let expected = fps.frame_to_ms(fps.ms_to_frame(end_ms_before) + 1);
    assert_eq!(end_ms_after, expected, "end moved by one snapped frame via arrow");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

#[test]
fn clicking_into_the_description_field_allows_typing() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let id = "ann_1795695302946_3863175b";
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{id}")}));
    d.frames(4);
    let panel = d.rect("panel.Annotations");
    for _ in 0..12 {
        let field = d.rect("review.inspector.description.en");
        if field[1] >= panel[1] && field[1] + field[3] <= panel[1] + panel[3] {
            break;
        }
        d.ok("ui.scroll", serde_json::json!({"x": panel[0] + 20.0, "y": panel[1] + panel[3] / 2.0, "dy": -300.0}));
        d.frames(2);
    }
    d.ok("ui.click", serde_json::json!({"id": "review.inspector.description.en"}));
    d.frames(4);
    d.harness.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("review.inspector.description.en")));
    d.frames(2);
    d.ok("ui.type", serde_json::json!({"text": "Test description"}));
    d.frames(4);
    assert_eq!(d.harness.state().ui.review_panel.inspector_description_en, "Test description", "description buffer updated");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

#[test]
fn inspector_controls_are_drawn_and_focusable() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let id = "ann_1795695302946_3863175b";
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{id}")}));
    d.frames(4);
    assert!(d.harness.state().ui.review_panel.selected_annotation.is_some(), "a span click selects an annotation");
    for element in ["review.inspector.topic", "review.inspector.description.fr", "review.inspector.save", "review.state.validated", "review.inspector.delete"] {
        let rect = d.rect(element);
        assert!(rect[2] > 0.0 && rect[3] > 0.0, "{element} has a real hit rect");
    }
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

#[test]
fn a_dialog_keeps_its_keys_instead_of_nudging_the_span() {
    use filmcraft_ui_egui::Dialog;
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let id = "ann_1795695302946_3863175b";
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{id}")}));
    d.frames(4);
    assert!(d.harness.state().ui.review_panel.selected_annotation.is_some(), "a span click selects an annotation");
    let before = std::fs::read(cut.join("review/annotations.json")).unwrap();
    d.harness.state_mut().dialog = Some(Dialog::About);
    d.frames(2);
    d.ok("ui.key", serde_json::json!({"key": "]" }));
    d.frames(4);
    assert_eq!(std::fs::read(cut.join("review/annotations.json")).unwrap(), before, "a dialog must not nudge the span");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

#[test]
fn disarmed_arrows_reach_the_normal_playhead_binding() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let id = "ann_1795695302946_3863175b";
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{id}.end")}));
    d.frames(4);
    assert_eq!(d.harness.state().ui.review_panel.selected_edge.as_deref(), Some("end"), "handle armed");
    let panel = d.rect("panel.Timeline");
    d.ok("ui.click", serde_json::json!({"x": panel[0] + panel[2] * 0.8, "y": panel[1] + panel[3] * 0.8}));
    d.frames(4);
    let before = std::fs::read(cut.join("review/annotations.json")).unwrap();
    let frame = |d: &Driver| -> i64 { d.harness.state().session.playhead().0 * 24_000 / (254_016_000_000 * 1_001) };
    let p0 = frame(&d);
    d.ok("ui.key", serde_json::json!({"key": "ArrowRight"}));
    d.frames(4);
    assert_eq!(frame(&d), p0 + 1, "the normal binding stepped exactly one frame");
    assert_eq!(std::fs::read(cut.join("review/annotations.json")).unwrap(), before, "spans unchanged");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

const HIT_ID: &str = "vhit_wc16affordance";

/// A loaded hit lane for one machine hit, so the hit-lane affordances can be driven headlessly.
fn hit_detail() -> afif_library::CutDetail {
    afif_library::CutDetail {
        summary: afif_library::CutSummary {
            id: "fr-stranger-things-s01e04-fr-stranger-things-s01e04".to_string(),
            path: afif_library::CutPath::new(PathBuf::from("/tmp/warncraft-hits")),
            language: Some("fr".to_string()),
            video: None,
            video_problem: None,
            derived: afif_library::DerivedState::Verified,
            hits_count: 1,
            events_count: 0,
            has_quality: false,
            stale: false,
            wordlist_stamp: None,
            subtitle_stamp: None,
        },
        hits: Some(afif_library::HitsLayer {
            lang: Some("fr".to_string()),
            wordlist: None,
            wordlist_file: None,
            subtitle: None,
            taxonomy_version: Some("0.2".to_string()),
            rubric_version: None,
            model: None,
            groups: vec![afif_library::HitGroup {
                id: Some(HIT_ID.to_string()),
                category: Some("profanity".to_string()),
                start_ms: Some(2_000),
                end_ms: Some(2_500),
                seg_start_ms: None,
                seg_end_ms: None,
                tier: Some(1),
                count: Some(1),
                agree: None,
                found_by: Vec::new(),
                timing: Some("word".to_string()),
                timing_untrusted: false,
                flags: Vec::new(),
                status: Some("review".to_string()),
                status_basis: None,
                restricted: false,
                entries: Vec::new(),
                text: Default::default(),
                locate: None,
                located: Vec::new(),
                sub_state: None,
                review: None,
                score: None,
                label: None,
            }],
            skipped: 0,
        }),
        visual_hits: None,
        events: None,
        quality: None,
        preview: afif_library::PreviewFiles { proxy: None, peaks: None, sprite: None },
        peaks: None,
        stages: Vec::new(),
        problems: Vec::new(),
    }
}

#[test]
fn clicking_a_machine_hit_selects_its_row_and_make_annotation_creates_one() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    {
        let detail = hit_detail();
        let review = &mut d.harness.state_mut().ui.review_panel;
        review.cut_path = cut.to_string_lossy().to_string();
        review.detail = Some(Arc::new(detail));
        review.tab = filmcraft_ui_egui::panels::review::Tab::Hits;
        review.annotations = Vec::new();
    }
    d.frames(6);
    let want = format!("timeline.hits.span.{HIT_ID}");
    let hits = d.elements("timeline.hits.span.");
    assert!(hits.iter().any(|e| e["id"].as_str() == Some(want.as_str())), "the hit span registers for the control channel: {hits:?}");
    // A lane click selects the hit and its list row, so Make annotation is one click away.
    d.ok("ui.click", serde_json::json!({"id": want}));
    d.frames(4);
    assert_eq!(d.harness.state().ui.review_panel.selected_hit.as_deref(), Some(HIT_ID), "a lane click selects the hit");
    assert_eq!(d.harness.state().ui.review_panel.selected, Some(0), "the lane click selects the hit's list row");
    // The affordance arms straight from the selected row.
    d.ok("ui.click", serde_json::json!({"id": "review.makeAnnotation"}));
    d.frames(4);
    let created = d.exec("review.annotations", serde_json::json!({"cutDir": cut.to_string_lossy()}));
    let anns = created["annotations"].as_array().cloned().unwrap_or_default();
    assert!(
        anns.iter().filter_map(|a| a.get("evidence").and_then(Value::as_array)).flatten().any(|x| x.as_str() == Some(&format!("hit:{HIT_ID}"))),
        "Make annotation created the hit annotation: {created}"
    );
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

fn retime_to_shot(stale: bool, shift: bool) -> (i64, i64) {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let text = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04/review/preview/shots.json")).unwrap();
    let file: Value = serde_json::from_str(&text).unwrap();
    let shots: Vec<i64> = file["cuts_ms"].as_array().unwrap().iter().filter_map(Value::as_i64).collect();
    assert_eq!(shots.len(), 416, "real shots fixture");
    {
        let review = &mut d.app().ui.review_panel;
        review.shots = shots.clone();
        review.shots_stale = stale;
        review.shots_last_ok = Some(true);
    }
    d.ok("ui.set", serde_json::json!({"timeline": {"pps": 8.0, "scroll": 0.0}}));
    d.frames(60);
    // Pick the first visible End handle and follow whichever annotation it belongs to.
    let handles: Vec<(String, [f32; 4])> = d
        .ok("ui.elements", serde_json::json!({"prefix": "timeline.review.span."}))
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["id"].as_str().is_some_and(|id| id.ends_with(".end")))
        .map(|e| (e["id"].as_str().unwrap().to_string(), f32x4(serde_json::from_value::<[f64; 4]>(e["rect"].clone()).unwrap())))
        .collect();
    let (handle_id, handle) = handles.first().expect("a visible end handle");
    let id = handle_id.strip_prefix("timeline.review.span.").unwrap().strip_suffix(".end").unwrap().to_string();
    let from = egui::pos2(handle[0] + handle[2] / 2.0, handle[1] + handle[3] / 2.0);
    let end_ms = d.harness.state().ui.review_panel.annotations.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(id.as_str())).unwrap()["span_ms"][1]
        .as_i64()
        .unwrap();
    let shot = *shots.iter().find(|s| **s > end_ms + 500).expect("a shot after the span");
    let target_ms = shot + 500; // inside 8 px (1000 ms at pps 8), off the grid by > half a frame
    let dx = (target_ms - end_ms) as f32 / 1_000.0 * 8.0;
    let to = from + egui::vec2(dx, 0.0);
    d.ok(
        "ui.drag",
        serde_json::json!({
            "from": {"x": from.x, "y": from.y},
            "to": {"x": to.x, "y": to.y},
            "steps": 12,
            "modifiers": {"shift": shift}
        }),
    );
    let dragged_id = d.harness.state().ui.review_panel.selected_annotation.clone().unwrap_or_else(|| id.clone());
    let anns = d.harness.state().ui.review_panel.annotations.clone();
    let end = anns.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(dragged_id.as_str())).unwrap()["span_ms"][1].as_i64().unwrap();
    let fps = afif_time::Fps::new(24_000, 1_001).unwrap();
    let grid = fps.frame_to_ms(fps.ms_to_frame(target_ms));
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
    (
        end,
        if shot == grid {
            -1
        } else if end == shot {
            0
        } else {
            1
        },
    )
}

#[test]
fn a_drag_snaps_to_a_real_shot_start_and_shift_uses_the_grid() {
    let (snapped, kind) = retime_to_shot(false, false);
    assert_eq!(kind, 0, "the end should land exactly on the real shot start, got {snapped}");
    let (with_shift, kind) = retime_to_shot(false, true);
    assert_eq!(kind, 1, "Shift must use the plain frame grid, got {with_shift}");
    let (stale, kind) = retime_to_shot(true, false);
    assert_eq!(kind, 1, "stale shots add no candidate, got {stale}");
}

/// The annotations in the scratch cut's file right now, as the engine lists them.
fn listed(d: &mut Driver, cut: &Path) -> Vec<Value> {
    let all = d.exec("review.annotations", serde_json::json!({"cutDir": cut.to_string_lossy()}));
    all["annotations"].as_array().cloned().unwrap_or_default()
}

/// The creation controls are pinned to the panel's foot, so selecting an annotation and scrolling
/// its inspector into view cannot hide New annotation. Assert that, then click.
fn click_new_annotation(d: &mut Driver) {
    let panel = d.rect("panel.Review");
    let button = d.rect("review.newAnnotation");
    assert!(
        button[1] >= panel[1] && button[1] + button[3] <= panel[1] + panel[3],
        "New annotation stays inside the panel after the inspector scrolls: button {button:?}, panel {panel:?}"
    );
    d.ok("ui.click", serde_json::json!({"id": "review.newAnnotation"}));
    d.frames(4);
}

/// The one annotation that is in the file now and was not in `before`.
fn the_new_one(d: &mut Driver, cut: &Path, before: &[Value]) -> Value {
    let known: Vec<&str> = before.iter().filter_map(|a| a["id"].as_str()).collect();
    let fresh: Vec<Value> = listed(d, cut).into_iter().filter(|a| a["id"].as_str().is_some_and(|id| !known.contains(&id))).collect();
    assert_eq!(fresh.len(), 1, "exactly one annotation was made: {fresh:?}");
    fresh[0].clone()
}

#[test]
fn new_annotation_makes_a_draft_from_a_topic_on_the_playhead_or_the_marks() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    // The cut's own language is what the description is written in.
    let mut detail = load_cut_detail(&cut);
    detail.summary.language = Some("fr".to_string());
    d.harness.state_mut().ui.review_panel.detail = Some(Arc::new(detail));
    d.frames(4);

    let rate = d.harness.state().session.sequence_rate();
    let fps = afif_time::Fps::new(u32::try_from(rate.num).unwrap(), u32::try_from(rate.den).unwrap()).unwrap();
    let seconds = d.harness.state().session.active_sequence().unwrap().duration().seconds();
    assert!(seconds > 8.0, "the demo sequence must be long enough for the frames used here; it is {seconds} s");
    let ops = d.history_ops(&cut);
    let before = listed(&mut d, &cut);

    d.harness.state_mut().ui.review_panel.new_topic = "violence.fighting".to_string();
    d.frames(2);

    // No marks: the topic on two seconds from the playhead.
    d.exec("playhead.set", serde_json::json!({"frame": 48}));
    d.frames(2);
    click_new_annotation(&mut d);
    let made = the_new_one(&mut d, &cut, &before);
    assert_eq!(made["topic"]["slug"], "violence.fighting");
    assert_eq!(made["state"], "draft");
    assert_eq!(made["evidence"], serde_json::json!([]), "no suggestion behind it, so no evidence links");
    assert_eq!(made["description"]["fr"], "Coups de poing, slapstick, combat à mains nues");
    let (start, end) = (made["span_ms"][0].as_i64().unwrap(), made["span_ms"][1].as_i64().unwrap());
    assert_eq!(start, fps.frame_to_ms(48), "it starts on the playhead's frame");
    assert!((end - start - 2_000).abs() <= fps.frame_to_ms(1), "two seconds long: {start}..{end}");
    assert_eq!(d.harness.state().ui.review_panel.selected_annotation.as_deref(), made["id"].as_str(), "the new annotation is selected");
    assert_eq!(d.history_ops(&cut), ops + 1, "one create line in the history");

    // In and Out marks: the marked range, with the Out frame included.
    let before = listed(&mut d, &cut);
    d.exec("playhead.set", serde_json::json!({"frame": 24}));
    d.exec("markers.markIn", serde_json::json!({}));
    d.exec("playhead.set", serde_json::json!({"frame": 47}));
    d.exec("markers.markOut", serde_json::json!({}));
    d.frames(2);
    let (mark_in, mark_out) = {
        let q = d.harness.state().session.active_sequence().unwrap();
        (q.mark_in, q.mark_out)
    };
    let (Some(mark_in), Some(mark_out)) = (mark_in, mark_out) else { panic!("In and Out were not both set: {mark_in:?} {mark_out:?}") };
    click_new_annotation(&mut d);
    let made = the_new_one(&mut d, &cut, &before);
    let span = [made["span_ms"][0].as_i64().unwrap(), made["span_ms"][1].as_i64().unwrap()];
    assert_eq!(span, [fps.frame_to_ms(rate.frame_at(mark_in)), fps.frame_to_ms(rate.frame_at(mark_out) + 1)], "the marked range, Out frame included");
    assert_eq!(d.history_ops(&cut), ops + 2, "one more create line");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// Which review panel owns `id` (by id prefix, not geometry — a just-revealed widget can sit
/// outside its panel's rect for a frame), for scrolling to it.
fn review_panel_of(d: &mut Driver, id: &str) -> String {
    let _ = d;
    if id.starts_with("review.patch") || id.starts_with("review.clip") || id.starts_with("review.apply") || id.starts_with("review.export") {
        "panel.PatchesApply".to_string()
    } else if id.starts_with("review.inspector")
        || id.starts_with("review.state")
        || id.starts_with("review.annotation")
        || id.starts_with("review.scene")
        || id.starts_with("review.sibling")
    {
        "panel.Annotations".to_string()
    } else {
        "panel.Review".to_string()
    }
}

/// Scroll the panel that owns `id` until it is inside that panel, then click. Steps are small:
/// a full-page scroll in a short panel overshoots the widget past the panel's top edge.
fn click_in_review_panel(d: &mut Driver, id: &str) {
    for _ in 0..40 {
        let panel_id = review_panel_of(d, id);
        let panel = d.rect(&panel_id);
        let r = d.rect(id);
        if r[1] >= panel[1] && r[1] + r[3] <= panel[1] + panel[3] {
            break;
        }
        let dy = if r[1] < panel[1] { 60.0 } else { -60.0 };
        d.ok("ui.scroll", serde_json::json!({"x": panel[0] + 20.0, "y": panel[1] + panel[3] / 2.0, "dy": dy}));
        d.frames(2);
    }
    d.click(id);
    d.frames(3);
}

/// Step 5: preset rectangle, export through the panel button, then apply a crop-sized result
/// through the command and find it over the main track on the rectangle.
#[test]
fn patch_preset_export_and_apply_round_trip() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let (fw, fh) = {
        let q = d.harness.state().session.active_sequence().unwrap();
        (q.settings.width, q.settings.height)
    };
    eprintln!(
        "DBG panels: review={:?} ann={:?} patches={:?}",
        d.elements("panel.Review").first().and_then(|e| e["rect"].as_array().cloned()),
        d.elements("panel.Annotations").first().and_then(|e| e["rect"].as_array().cloned()),
        d.elements("panel.PatchesApply").first().and_then(|e| e["rect"].as_array().cloned())
    );
    d.snapshot("patches-debug", None);
    eprintln!("DBG center before = {:?}", d.elements("review.patch.center").first().and_then(|e| e["rect"].as_array().cloned()));
    click_in_review_panel(&mut d, "review.patch.center");
    eprintln!(
        "DBG center after = {:?} rect={:?}",
        d.elements("review.patch.center").first().and_then(|e| e["rect"].as_array().cloned()),
        d.harness.state().ui.review_panel.patch_rect
    );
    let rect = d.harness.state().ui.review_panel.patch_rect;
    assert_eq!(rect, Some([0.25, 0.25, 0.5, 0.5]), "the preset centres a half-frame rectangle");

    d.exec("playhead.set", serde_json::json!({"frame": 24}));
    d.exec("markers.markIn", serde_json::json!({}));
    d.exec("playhead.set", serde_json::json!({"frame": 72}));
    d.exec("markers.markOut", serde_json::json!({}));
    d.frames(2);
    click_in_review_panel(&mut d, "review.patch.export");

    let patches = cut.join("review/patches");
    let jobs: Vec<PathBuf> = std::fs::read_dir(&patches).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    assert_eq!(jobs.len(), 1, "one patch job was exported: {jobs:?}");
    let job_dir = &jobs[0];
    for name in ["frame.png", "mask.png", "patch.json"] {
        assert!(job_dir.join(name).is_file(), "{name} was written");
    }
    let sidecar: Value = serde_json::from_slice(&std::fs::read(job_dir.join("patch.json")).unwrap()).unwrap();
    let want = |f: f64, n: f64| (f * n).round() as i64;
    assert_eq!(
        sidecar["rect"],
        serde_json::json!({"x": want(0.25, fw as f64), "y": want(0.25, fh as f64), "w": want(0.5, fw as f64), "h": want(0.5, fh as f64)}),
        "the sidecar carries the rectangle in frame pixels"
    );
    let job_id = sidecar["job"].as_str().unwrap().to_string();
    assert!(d.has(&format!("review.patch.row.{job_id}")), "the job is listed in the panel");

    // A crop-sized result, as a crop-and-inpaint tool returns.
    let result = cut.join("result.png");
    image::RgbaImage::from_pixel(64, 36, image::Rgba([200, 40, 40, 255])).save(&result).unwrap();
    let applied = d.exec("review.patchApply", serde_json::json!({"cutDir": cut.to_string_lossy(), "job": job_id, "path": result.to_string_lossy()}));
    assert_eq!(applied["fit"], "contain");
    let mark_in = d.harness.state().session.active_sequence().unwrap().mark_in.unwrap();
    let seq = d.harness.state().session.active_sequence().unwrap();
    let top = seq.video_tracks.last().unwrap();
    assert_eq!(top.items.len(), 1, "the result sits alone on the top track");
    assert_eq!(top.items[0].range().start, mark_in, "it starts at the marked range");
    let motion = top.items[0].effect("motion").unwrap();
    let pos = motion.param("position").unwrap().value.clone();
    assert_eq!(pos, filmcraft_project::ParamValue::Vec2(filmcraft_geom::Vec2::new(fw as f64 / 2.0, fh as f64 / 2.0)), "centred on the rectangle");

    // The job row now shows the result as imported; removing it takes the placed clip back off.
    click_in_review_panel(&mut d, "review.patch.export");
    d.frames(3);
    assert!(d.has(&format!("review.patch.imported.{job_id}")), "the panel shows the result is imported");
    assert!(d.has(&format!("review.patch.remove.{job_id}")), "the panel offers removing the result");
    assert!(d.has(&format!("review.patch.seek.{job_id}")), "the panel offers skipping to the annotation");
    d.exec("playhead.set", serde_json::json!({"frame": 200}));
    click_in_review_panel(&mut d, &format!("review.patch.seek.{job_id}"));
    d.frames(3);
    assert_eq!(d.harness.state().session.playhead().0, sidecar["startTick"].as_i64().unwrap(), "the playhead jumped to the annotation span start");
    click_in_review_panel(&mut d, &format!("review.patch.remove.{job_id}"));
    d.frames(3);
    assert!(!d.has(&format!("review.patch.imported.{job_id}")), "after removal the panel no longer shows it imported");
    let seq = d.harness.state().session.active_sequence().unwrap();
    assert!(seq.video_tracks.last().unwrap().items.is_empty(), "the placed result clip was removed");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// External clip edit: Export clip range through the panel button writes a video job, and its
/// result (here the exported range itself, as an external edit would return) applies onto a new
/// track with the Audio box offered.
#[test]
fn clip_export_and_apply_round_trip() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    click_in_review_panel(&mut d, "review.patch.full");
    d.exec("playhead.set", serde_json::json!({"frame": 24}));
    d.exec("markers.markIn", serde_json::json!({}));
    d.exec("playhead.set", serde_json::json!({"frame": 72}));
    d.exec("markers.markOut", serde_json::json!({}));
    d.frames(2);
    click_in_review_panel(&mut d, "review.clip.export");

    let patches = cut.join("review/patches");
    let jobs: Vec<PathBuf> = std::fs::read_dir(&patches).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    assert_eq!(jobs.len(), 1, "one clip job was exported: {jobs:?}");
    let job_dir = &jobs[0];
    for name in ["range.mp4", "frame.png", "mask.png", "patch.json"] {
        assert!(job_dir.join(name).is_file(), "{name} was written");
    }
    let sidecar: Value = serde_json::from_slice(&std::fs::read(job_dir.join("patch.json")).unwrap()).unwrap();
    assert_eq!(sidecar["kind"], "clip");
    let job_id = sidecar["job"].as_str().unwrap().to_string();
    assert!(d.has(&format!("review.patch.row.{job_id}")), "the job is listed in the panel");
    assert!(d.has(&format!("review.patch.audio.{job_id}")), "clip jobs offer the Audio box");

    let applied =
        d.exec("review.patchApply", serde_json::json!({"cutDir": cut.to_string_lossy(), "job": job_id, "path": job_dir.join("range.mp4").to_string_lossy()}));
    assert_eq!(applied["kind"], "clip");
    assert_eq!(applied["shorter"], false);
    let mark_in = d.harness.state().session.active_sequence().unwrap().mark_in.unwrap();
    let seq = d.harness.state().session.active_sequence().unwrap();
    let top = seq.video_tracks.last().unwrap();
    assert_eq!(top.items.len(), 1, "the edited clip sits alone on the top track");
    assert_eq!(top.items[0].range().start, mark_in, "it starts at the marked range");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// Step 6: toggling Apply stores the engine plan on the session and lists its rows; toggling
/// again clears it. The cut's file is crafted so the default profile mutes one annotation,
/// skips another, and leaves a third (below its rule's severity) alone.
#[test]
fn apply_toggle_stores_the_plan_and_lists_its_rows() {
    let cut = scratch_cut();
    let ann = |id: &str, slug: &str, tier: u64, span: [i64; 2]| {
        serde_json::json!({"id": id, "cut": "cut", "span_ms": span, "topic": {"slug": slug, "tier": tier},
                           "state": "validated", "created_ms": 1, "updated_ms": 1})
    };
    let ann_path = cut.join("review/annotations.json");
    let mut file: Value = serde_json::from_slice(&std::fs::read(&ann_path).unwrap()).unwrap();
    file["annotations"] = serde_json::json!([
        ann("a1", "language.profanity", 2, [1_000, 9_000]),
        ann("a2", "sex.nudity", 4, [2_000, 4_000]),
        ann("a3", "violence.fighting", 1, [5_000, 6_000]),
    ]);
    std::fs::write(&ann_path, serde_json::to_string_pretty(&file).unwrap()).unwrap();

    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let plan = d.harness.state().ui.review_panel.apply_plan.clone().expect("the plan was built on load");
    assert_eq!(plan["mutes"], serde_json::json!([[1000, 2000], [4000, 9000]]), "the profanity mute loses its middle to the nudity cut");
    assert_eq!(plan["skips"], serde_json::json!([[2000, 4000]]));
    assert!(d.has("review.apply.toggle"));
    assert!(d.has("review.apply.summary"));

    click_in_review_panel(&mut d, "review.apply.toggle");
    assert!(d.harness.state().session.review_apply.is_some(), "the plan is stored for playback");
    assert!(d.harness.state().ui.review_panel.apply_on);
    assert_eq!(d.ids("review.apply.row.").len(), 2, "one row per acted edit: {}", d.ids("review.apply.row.").join(","));

    click_in_review_panel(&mut d, "review.apply.toggle");
    assert!(d.harness.state().session.review_apply.is_none(), "toggling off clears the stored plan");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// The Player view inside Export shows the same plan the Apply panel resolved — merged bands
/// over the mini timeline, totals and rules in the sidebar — and its Apply profile toggle is
/// the panel's: on stores the engine plan for playback.
#[test]
fn export_player_view_shows_the_plan_bands_and_applies_on_toggle() {
    let cut = scratch_cut();
    let ann = |id: &str, slug: &str, tier: u64, span: [i64; 2]| {
        serde_json::json!({"id": id, "cut": "cut", "span_ms": span, "topic": {"slug": slug, "tier": tier},
                           "state": "validated", "created_ms": 1, "updated_ms": 1})
    };
    let ann_path = cut.join("review/annotations.json");
    let mut file: Value = serde_json::from_slice(&std::fs::read(&ann_path).unwrap()).unwrap();
    file["annotations"] = serde_json::json!([
        ann("a1", "language.profanity", 2, [1_000, 9_000]),
        ann("a2", "sex.nudity", 4, [2_000, 4_000]),
        ann("a3", "violence.fighting", 1, [5_000, 6_000]),
    ]);
    std::fs::write(&ann_path, serde_json::to_string_pretty(&file).unwrap()).unwrap();

    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    d.ok("ui.set", serde_json::json!({"mode": "export", "export": {"view": "player"}}));
    d.frames(4);
    for id in [
        "export.player.band.skip.0",
        "export.player.band.mute.0",
        "export.player.band.mute.1",
        "export.player.summary",
        "export.player.timeline",
        "export.player.category.language",
        "export.player.category.sex",
        "export.player.applyToggle",
    ] {
        assert!(d.has(id), "player shows {id}");
    }
    assert!(!d.has("export.player.noCut"), "a cut is open, so the bands replace the empty state");
    let summary = d.ok("ui.elements", serde_json::json!({"prefix": "export.player.summary"}));
    let summary_text = summary[0]["label"].as_str().unwrap_or("");
    assert!(
        summary_text.contains("Removed 2.0s (1 cuts)") && summary_text.contains("Muted 6.0s (2)"),
        "plan totals read as numbers, not placeholders: {summary_text}"
    );
    assert!(!d.has("export.player.rule.1.topic"), "categories start collapsed, like Warnwatch's");

    d.click("export.player.applyToggle");
    d.frames(3);
    assert!(d.harness.state().session.review_apply.is_some(), "the Player toggle stores the plan for playback");
    assert!(d.harness.state().ui.review_panel.apply_on);

    // Choose what happens per topic, in the player: profanity (rule 1) mute -> skip. The saved
    // profile changes, the plan rebuilds (profanity's mute becomes part of the skip), and
    // because Apply is on the stored playback plan is rebuilt too.
    d.click("export.player.category.language");
    d.frames(3);
    assert!(d.has("export.player.rule.1.topic"), "expanding the category shows its rules");
    d.snapshot("export-player-profile", None);
    d.click("export.player.rule.1.action");
    d.frames(2);
    d.click("export.player.rule.1.action.skip");
    d.frames(3);
    let profile = d.harness.state().session.review_profile.clone();
    assert_eq!(profile.rules[1].topic, "language.profanity");
    assert_eq!(profile.rules[1].action, "skip", "the chosen action was saved: {profile:?}");
    assert!(d.harness.state().session.review_apply.is_some(), "applying stays on after a profile edit");
    assert!(d.has("export.player.band.skip.0"));
    assert!(!d.has("export.player.band.mute.0"), "the profanity mute is gone from the rebuilt plan");

    // And a whole category at once: add the sex. prefix rule, which then edits like any rule.
    d.click("export.player.category.sex");
    d.frames(3);
    assert!(d.has("export.player.category.sex.addPrefix"), "a category without a prefix rule offers to add one");
    d.click("export.player.category.sex.addPrefix");
    d.frames(3);
    let profile = d.harness.state().session.review_profile.clone();
    assert!(profile.rules.iter().any(|r| r.topic == "sex."), "the category-prefix rule was saved: {profile:?}");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// The Player's Send to Queue bakes the open cut's applied edits into the queued item —
/// even with the Apply toggle off, because the Player is the delivery audition: its files
/// carry the edits. The item snapshots the bake (removed/muted totals inside its range).
#[test]
fn export_player_send_to_queue_bakes_the_applied_edits() {
    let cut = scratch_cut();
    let ann = |id: &str, slug: &str, tier: u64, span: [i64; 2]| {
        serde_json::json!({"id": id, "cut": "cut", "span_ms": span, "topic": {"slug": slug, "tier": tier},
                           "state": "validated", "created_ms": 1, "updated_ms": 1})
    };
    let ann_path = cut.join("review/annotations.json");
    let mut file: Value = serde_json::from_slice(&std::fs::read(&ann_path).unwrap()).unwrap();
    file["annotations"] = serde_json::json!([ann("a1", "language.profanity", 2, [1_000, 9_000]), ann("a2", "sex.nudity", 4, [2_000, 4_000]),]);
    std::fs::write(&ann_path, serde_json::to_string_pretty(&file).unwrap()).unwrap();

    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    d.ok("ui.set", serde_json::json!({"mode": "export", "export": {"view": "player"}}));
    d.frames(4);
    assert!(!d.harness.state().ui.review_panel.apply_on, "the bake must not depend on the playback toggle");
    assert!(d.has("export.sendToQueue"), "the Player sidebar shows Send to Queue");
    d.click("export.sendToQueue");
    d.frames(3);
    let items = d.ok("engine.execute", serde_json::json!({"command": "export.queue.list", "params": {}}));
    let items = items["items"].as_array().expect("the queue lists its items");
    assert_eq!(items.len(), 1, "one item was queued: {items:?}");
    assert_eq!(items[0]["appliedEdits"], true, "the queued item carries the bake: {items:?}");
    // Frame-snapped at the demo sequence's 23.976 fps, so totals land within a frame of the plan's.
    let removed = items[0]["removedMs"].as_i64().unwrap();
    let muted = items[0]["mutedMs"].as_i64().unwrap();
    assert!((2_000 - 25..=2_000 + 25).contains(&removed), "the nudity skip [2000, 4000]: {items:?}");
    assert!((6_000 - 25..=6_000 + 25).contains(&muted), "the profanity mute around the skip: {items:?}");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// Topic menus group the 43 topics under dim category section titles (SEX, VIOLENCE, …)
/// instead of one flat list; the titles are registered elements, one per taxonomy category.
#[test]
fn topic_menus_group_topics_under_category_titles() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    assert!(d.has("review.newAnnotation.topic"), "the New annotation topic menu is in the footer");
    d.click("review.newAnnotation.topic");
    d.frames(3);
    for category in afif_taxonomy::CATEGORIES {
        assert!(d.has(&format!("review.topicMenu.section.{category}")), "section {category} is titled");
    }
    let sections = d.ok("ui.elements", serde_json::json!({"prefix": "review.topicMenu.section."}));
    let labels: Vec<&str> = sections.as_array().unwrap().iter().filter_map(|e| e["label"].as_str()).collect();
    assert!(labels.contains(&"SEX") && labels.contains(&"LANGUAGE") && labels.contains(&"CULTURE"), "titles are the uppercase category names: {labels:?}");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// Regression (owner-found): turning Apply on stores the playback ranges, but an annotation
/// created afterwards only refreshed the displayed plan — the stored ranges never gained its
/// mute, so Player playback played it aloud. Creating one through the real shortcut flow must
/// refresh the stored plan without re-toggling.
#[test]
fn a_new_annotation_reaches_the_stored_playback_plan_without_retoggling() {
    let cut = scratch_cut();
    let ann_path = cut.join("review/annotations.json");
    let mut file: Value = serde_json::from_slice(&std::fs::read(&ann_path).unwrap()).unwrap();
    file["annotations"] = serde_json::json!([
        {"id": "a1", "cut": "cut", "span_ms": [2_000, 4_000], "topic": {"slug": "sex.nudity", "tier": 4},
         "state": "validated", "created_ms": 1, "updated_ms": 1},
    ]);
    std::fs::write(&ann_path, serde_json::to_string_pretty(&file).unwrap()).unwrap();

    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    click_in_review_panel(&mut d, "review.apply.toggle");
    let stored = d.harness.state().session.review_apply.clone().expect("apply on stores the plan");
    assert_eq!(stored.skips.len(), 1, "the nudity cut is stored: {stored:?}");
    assert!(stored.mutes.is_empty(), "nothing to mute yet: {stored:?}");

    // A new profanity annotation through the real creation flow, proposed at the 10s playhead.
    // The scratch cut has no derived language, so say what language the draft is written in.
    let mut detail = load_cut_detail(&cut);
    detail.summary.language = Some("fr".to_string());
    d.harness.state_mut().ui.review_panel.detail = Some(Arc::new(detail));
    let rate = d.harness.state().session.sequence_rate();
    d.harness.state_mut().ui.review_panel.new_topic = "language.profanity".to_string();
    d.exec("playhead.set", serde_json::json!({"frame": rate.frame_at(filmcraft_time::Tick::from_seconds_f64(10.0))}));
    d.frames(2);
    let modifiers = egui::Modifiers { shift: true, command: true, ctrl: !cfg!(target_os = "macos"), mac_cmd: cfg!(target_os = "macos"), ..Default::default() };
    let key = |pressed: bool| egui::Event::Key { key: egui::Key::N, physical_key: None, pressed, repeat: false, modifiers };
    d.send(key(true));
    d.send(key(false));
    d.frames(4);

    let stored = d.harness.state().session.review_apply.clone().expect("apply is still on");
    let (w0, w1) =
        (rate.tick_of(rate.frame_at(filmcraft_time::Tick::from_seconds_f64(10.0))), rate.tick_of(rate.frame_at(filmcraft_time::Tick::from_seconds_f64(12.0))));
    assert!(stored.mutes.iter().any(|(s, e)| *e > w0 && *s < w1), "the new profanity mute reached the stored playback plan without re-toggling: {stored:?}");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// Warnwatch's play-at button, in both Edit homes of an annotation: the Annotations panel row
/// and the timeline span. Clicking either seeks to the annotation's start and opens the
/// Export Player there.
#[test]
fn annotation_open_player_buttons_seek_and_switch_to_the_player() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);

    // The Annotations panel button of the first listed annotation.
    let els = d.ok("ui.elements", serde_json::json!({"prefix": "review.annotation."}));
    let el = els
        .as_array()
        .expect("elements array")
        .iter()
        .find(|e| e["id"].as_str().is_some_and(|id| id.contains(".openPlayer")))
        .expect("an openPlayer button is listed");
    let ann_id = el["id"].as_str().unwrap().trim_start_matches("review.annotation.").trim_end_matches(".openPlayer").to_string();
    let start_ms = listed(&mut d, &cut)
        .iter()
        .find(|a| a["id"].as_str() == Some(ann_id.as_str()))
        .and_then(|a| a["span_ms"].as_array())
        .and_then(|s| s.first())
        .and_then(Value::as_i64)
        .expect("the annotation's span");
    click_in_review_panel(&mut d, &format!("review.annotation.{ann_id}.openPlayer"));
    assert_eq!(d.harness.state().ui.mode, filmcraft_ui_egui::state::Mode::Export, "the panel button opens Export");
    assert_eq!(d.harness.state().ui.export.view, "player", "…in the Player view");
    let at = d.harness.state().session.playhead().seconds();
    assert!((at - start_ms as f64 / 1000.0).abs() < 0.15, "playhead at the annotation start ({start_ms}ms): {at}s");

    // Back in Edit, the same button on the timeline span does the same journey.
    d.ok("ui.set", serde_json::json!({"mode": "edit"}));
    d.frames(3);
    let span_id = listed(&mut d, &cut).first().expect("a fixture annotation")["id"].as_str().unwrap().to_string();
    assert!(d.has(&format!("timeline.review.span.{span_id}.openPlayer")), "the timeline span carries the button");
    d.click(&format!("timeline.review.span.{span_id}.openPlayer"));
    d.frames(3);
    assert_eq!(d.harness.state().ui.export.view, "player", "the timeline button reopens the Player");
    let at = d.harness.state().session.playhead().seconds();
    assert!((at - 1.0).abs() < 0.15, "fixture spans start at 1s: {at}s");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// The Inspector's tier buttons retier the selected annotation through `review.updateAnnotation`.
#[test]
fn inspector_tier_buttons_retier_the_annotation() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let before = listed(&mut d, &cut);
    let target = before.first().expect("a fixture annotation");
    let id = target["id"].as_str().unwrap().to_string();
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{id}")}));
    d.frames(4);
    // Every fixture span is [1000, 3000], so the click lands on one of them; retier whichever it selected.
    let id = d.harness.state().ui.review_panel.selected_annotation.clone().expect("a span click selects an annotation");
    let current = listed(&mut d, &cut).iter().find(|a| a["id"] == id).unwrap()["topic"]["tier"].as_u64().unwrap_or(1);
    let other = current % 4 + 1;
    click_in_review_panel(&mut d, &format!("review.inspector.tier.{other}"));
    let after = listed(&mut d, &cut);
    let ann = after.iter().find(|a| a["id"] == id).expect("still listed");
    assert_eq!(ann["topic"]["tier"], other, "tier {current} became {other} through the Inspector");
    // The other annotations kept their tiers.
    for (b, a) in before.iter().zip(&after) {
        if b["id"] != id {
            assert_eq!(a["topic"]["tier"], b["topic"]["tier"]);
        }
    }
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// Cmd/Ctrl+Shift+N makes an annotation from the chosen topic, like the New annotation button.
#[test]
fn shortcut_new_annotation_makes_a_draft() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    // The cut's own language is what the description is written in (as in the button test).
    let mut detail = load_cut_detail(&cut);
    detail.summary.language = Some("fr".to_string());
    d.harness.state_mut().ui.review_panel.detail = Some(Arc::new(detail));
    d.harness.state_mut().ui.review_panel.new_topic = "violence.fighting".to_string();
    d.exec("playhead.set", serde_json::json!({"frame": 48}));
    d.frames(2);
    let before = listed(&mut d, &cut);
    let modifiers = egui::Modifiers { shift: true, command: true, ctrl: !cfg!(target_os = "macos"), mac_cmd: cfg!(target_os = "macos"), ..Default::default() };
    let key = |pressed: bool| egui::Event::Key { key: egui::Key::N, physical_key: None, pressed, repeat: false, modifiers };
    d.send(key(true));
    d.send(key(false));
    d.frames(4);
    let made = the_new_one(&mut d, &cut, &before);
    assert_eq!(made["topic"]["slug"], "violence.fighting");
    assert_eq!(made["topic"]["tier"], 2, "the shortcut makes the same draft as the button (Studio tier)");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

/// Drawing the rectangle on the Program picture: arm, drag a quarter-to-three-quarter box, and
/// the stored rectangle follows the picture fractions.
#[test]
fn patch_rectangle_drags_on_the_program_picture() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    d.harness.state_mut().ui.review_panel.patch_rect = None;
    click_in_review_panel(&mut d, "review.patch.arm");
    assert!(d.has("review.patch.draw"), "while armed the picture advertises the draw surface");
    let pic = d.rect("program.picture");
    let from = egui::pos2(pic[0] + pic[2] * 0.25, pic[1] + pic[3] * 0.25);
    let to = egui::pos2(pic[0] + pic[2] * 0.75, pic[1] + pic[3] * 0.75);
    d.drag(from, to, false);
    let rect = d.harness.state().ui.review_panel.patch_rect.expect("the drag sets a rectangle");
    assert!((rect[0] - 0.25).abs() < 0.05 && (rect[1] - 0.25).abs() < 0.05, "starts at the press: {rect:?}");
    assert!(rect[2] > 0.3 && rect[3] > 0.3, "covers most of the drag: {rect:?}");
    assert!(rect[0] + rect[2] <= 1.0 && rect[1] + rect[3] <= 1.0, "stays inside the frame: {rect:?}");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}
