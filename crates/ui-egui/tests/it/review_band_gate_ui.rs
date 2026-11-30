//! WC14c: the timeline reserves review-lane space only when a cut is open.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::support::{Drive, Launch, builder, demo_session, driver};
use afif_library::load_cut_detail;
use serde_json::json;

driver! {
    Driver;
}

fn scratch_cut() -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let cut = std::env::temp_dir().join(format!("warncraft-band-gate-{nanos}"));
    std::fs::create_dir_all(cut.join("review")).unwrap();
    let file = afif_model::annotations::AnnotationsFile::empty("fr", 0);
    std::fs::write(cut.join("review/annotations.json"), serde_json::to_vec(&file).unwrap()).unwrap();
    cut
}

fn open(d: &mut Driver, cut: &Path) {
    let detail = load_cut_detail(cut);
    let review = &mut d.harness.state_mut().ui.review_panel;
    review.cut_path = cut.to_string_lossy().to_string();
    review.detail = Some(Arc::new(detail));
    d.ok("ui.panel.show", json!({"panel": "Timeline"}));
    d.ok("ui.panel.show", json!({"panel": "Review"}));
    d.frames(6);
}

#[test]
fn no_cut_leaves_the_tracks_full_height() {
    let mut d = Driver::demo();
    d.frames(4);
    assert!(d.harness.state().tl.review_band.is_none(), "with no cut open the review band must not take track space");
}

#[test]
fn an_open_cut_reserves_the_review_band() {
    let cut = scratch_cut();
    let mut d = Driver::open(demo_session(), builder());
    open(&mut d, &cut);
    assert!(d.harness.state().tl.review_band.is_some(), "an open cut reserves the review band");
    let _ = std::fs::remove_dir_all(&cut);
}
