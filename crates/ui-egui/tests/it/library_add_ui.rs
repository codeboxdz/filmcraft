//! Library: add an episode from the UI, then process it from its Unprocessed card.

use std::path::PathBuf;

use serde_json::json;

use crate::support::{Drive, Launch, builder, demo_session, driver};

driver!(Driver);

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("warncraft-library-add-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn add_episode_dialog_ingests_a_linked_pending_cut() {
    let root = scratch("root");
    let source = scratch("source");
    let video = source.join("My Show - S01E01 - en.mkv");
    std::fs::write(&video, b"video").unwrap();

    let mut d = Driver::open(demo_session(), builder());
    d.app().ui.library.root = root.to_string_lossy().into_owned();
    d.ok("engine.execute", json!({"command": "mode.library", "params": {}}));
    d.frames(8);
    assert!(d.has("library.addEpisode"), "the Library offers Add episode");
    assert!(d.has("library.pipelineChange"), "the Library offers a Pipeline folder picker");
    d.click("library.addEpisode");
    d.frames(3);
    assert!(d.has("library.add.title"), "the dialog opens with a title field");

    {
        let lib = &mut d.app().ui.library;
        let draft = lib.add_dialog.as_mut().expect("dialog draft");
        draft.title = "My Show - S01E01".to_string();
        draft.video = video.to_string_lossy().into_owned();
        draft.mode = "link".to_string();
    }
    d.frames(2);
    d.click("library.add.submit");
    d.frames(8);

    let cut = root.join("my-show-s01e01");
    assert!(cut.join("My Show - S01E01 - en.mkv").is_file(), "the video was linked into the new cut folder");
    assert_eq!(d.app().ui.library.view, "unprocessed", "after adding, the Library shows Unprocessed");
    assert!(d.has("library.pending.my-show-s01e01"), "the new episode is listed as pending: {:?}", d.ids("library.pending."));
    assert!(d.has("library.pending.process.my-show-s01e01"), "the pending card offers Process");

    d.click("library.pending.process.my-show-s01e01");
    d.frames(3);
    assert!(d.has("library.process.submit"), "the Process dialog opens");
    let stages = d.app().ui.library.process_dialog.as_ref().expect("process draft").stages();
    assert_eq!(stages, ["asr", "rebuild", "locate", "rebuild", "vision"], "the full default sequence is preselected");

    // The remembered pipeline folder survives a state round-trip (saved beside preferences.json).
    let pipe_root = scratch("pipe");
    d.app().ui.library.pipeline_root = pipe_root.to_string_lossy().into_owned();
    let saved = d.app().ui.library.save(&root.join("library.json")).is_ok();
    assert!(saved);
    let restored = filmcraft_ui_egui::panels::library::LibraryState::load(&root.join("library.json"));
    assert_eq!(restored.pipeline_root, pipe_root.to_string_lossy());
    assert_eq!(restored.effective_pipeline_root(), pipe_root.to_string_lossy());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&source);
}
