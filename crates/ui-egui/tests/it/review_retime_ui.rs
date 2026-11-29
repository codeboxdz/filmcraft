//! Raw-pointer retime of an annotation handle: Escape restores, a finished drag writes one op.
//! Driven headlessly through the real egui widgets, not through the engine command.

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    d.ok("ui.panel.show", serde_json::json!({"panel": "Review"}));
    d.frames(6);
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
fn typing_in_the_inspector_description_works_after_selecting_a_span() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let id = "ann_1795695302946_3863175b";
    // Select the span.
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{id}")}));
    d.frames(4);
    // Click the description field to focus it.
    d.ok("ui.click", serde_json::json!({"id": "review.inspector.description.en"}));
    d.frames(4);
    // Type some text.
    d.ok("ui.type", serde_json::json!({"text": "Test description"}));
    d.frames(4);
    // Verify the buffer was updated.
    let state = d.harness.state();
    assert_eq!(state.ui.review_panel.inspector_description_en, "Test description");
    let _ = std::fs::remove_dir_all(cut.parent().unwrap());
}

#[test]
fn selecting_a_span_does_not_steal_keyboard_focus_from_the_timeline() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    let id = "ann_1795695302946_3863175b";
    // Click the span to select it.
    d.ok("ui.click", serde_json::json!({"id": format!("timeline.review.span.{id}")}));
    d.frames(4);
    assert!(d.harness.state().ui.review_panel.selected_annotation.is_some(), "span click selects annotation");
    // The inspector should not have grabbed focus; text_edit_focused should be false.
    let focused = d.harness.state().ui.review_panel.selected_annotation.is_some();
    assert!(focused, "annotation is selected");
    // Verify no text edit is focused by checking that the timeline can still receive keyboard input.
    // We simulate a nudge command which would fail if a text edit was focused in the real app,
    // but here we just assert the state doesn't force focus.
    let state = d.harness.state();
    assert!(state.ui.review_panel.selected_annotation.is_some());
    // The inspector focus flag should be false (we dropped request_focus).
    assert!(!state.ui.review_panel.inspector_focus, "inspector_focus should be false after span click");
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
