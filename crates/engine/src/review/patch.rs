//! Patch jobs (Step 5): a Program frame plus a rectangle mask, out and back.
//!
//! The reviewer marks a span, draws a rectangle on the Program monitor, and exports that frame at
//! the span's start with the rectangle as a white-on-black mask, into
//! `<cut>/review/patches/<job>/` (`frame.png`, `mask.png`, `patch.json`). An external inpainting
//! tool (ComfyUI or hand work) returns a result file; `review.patchApply` imports it into the
//! Project and places it on a new video track over the main track for the job's span. A result
//! exactly the rectangle's size is positioned and scaled onto the rectangle; a full-frame result
//! needs no transform; anything else is fitted inside the rectangle. The export is a file
//! round-trip only: no tool is contacted, and a job whose result never arrives is just files.

use std::path::{Path, PathBuf};

use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::commands::bad;
use crate::review::{cut_dir, now_ms, sequence_fps, write_dir};
use crate::{Result, Session};

/// One exported patch job, as written to and read back from its `patch.json` sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    id: String,
    dir: PathBuf,
    start: Tick,
    end: Tick,
    frame_w: u32,
    frame_h: u32,
    rect: (i64, i64, i64, i64),
    created_ms: i64,
}

fn patches_dir(cut: &Path) -> PathBuf {
    cut.join("review").join("patches")
}

fn parse_job(job: &Value, dir: &Path) -> Result<Job> {
    let bad_job = |what: &str| bad("review.patches", format!("{}: {what}", dir.display()));
    let text = |key: &str| job.get(key).and_then(Value::as_str).map(str::to_string).ok_or_else(|| bad_job(&format!("missing {key}")));
    let num = |key: &str| job.get(key).and_then(Value::as_i64).ok_or_else(|| bad_job(&format!("missing {key}")));
    let rect = job.get("rect").ok_or_else(|| bad_job("missing rect"))?;
    let field = |key: &str| rect.get(key).and_then(Value::as_i64).ok_or_else(|| bad_job(&format!("rect.{key} missing")));
    let _ = text("job")?;
    Ok(Job {
        id: job["job"].as_str().unwrap_or_default().to_string(),
        dir: dir.to_path_buf(),
        start: Tick(num("startTick")?),
        end: Tick(num("endTick")?),
        frame_w: u32::try_from(num("frameWidth")?).map_err(|_| bad_job("frameWidth"))?,
        frame_h: u32::try_from(num("frameHeight")?).map_err(|_| bad_job("frameHeight"))?,
        rect: (field("x")?, field("y")?, field("w")?, field("h")?),
        created_ms: job.get("createdMs").and_then(Value::as_i64).unwrap_or(0),
    })
}

fn read_job(cut: &Path, id: &str) -> Result<Job> {
    // A job id names one folder directly under review/patches; anything else (a separator, `..`)
    // is refused rather than resolved, so a caller cannot point the reader at another cut's files.
    if id.is_empty() || id.contains(['/', '\\']) || id == "." || id == ".." {
        return Err(bad("review.patchApply", format!("unknown patch job {id:?}")));
    }
    let dir = patches_dir(cut).join(id);
    let bytes = std::fs::read(dir.join("patch.json")).map_err(|e| bad("review.patchApply", format!("patch job {id}: {e}")))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| bad("review.patchApply", format!("patch job {id}: {e}")))?;
    let job = parse_job(&value, &dir)?;
    if job.id != id {
        return Err(bad("review.patchApply", format!("patch job {id}: sidecar names a different job")));
    }
    Ok(job)
}

fn rect_param(p: &Value, cmd: &str, frame_w: i64, frame_h: i64) -> Result<(i64, i64, i64, i64)> {
    let rect = p.get("rect").ok_or_else(|| bad(cmd, "need rect {x,y,w,h} in frame pixels"))?;
    let field = |key: &str| rect.get(key).and_then(Value::as_i64).ok_or_else(|| bad(cmd, format!("rect.{key} must be an integer")));
    let (x, y, w, h) = (field("x")?, field("y")?, field("w")?, field("h")?);
    if w < 1 || h < 1 || x < 0 || y < 0 || x + w > frame_w || y + h > frame_h {
        return Err(bad(cmd, format!("rect {{x:{x}, y:{y}, w:{w}, h:{h}}} does not fit the {frame_w}x{frame_h} frame")));
    }
    Ok((x, y, w, h))
}

fn tick_param(p: &Value, key: &str, cmd: &str) -> Result<Tick> {
    p.get(key).and_then(Value::as_i64).map(Tick).ok_or_else(|| bad(cmd, format!("need {key} in ticks")))
}

/// Export the Program frame at `startTick` with the `rect` mask, for `endTick`'s span.
pub(crate) fn export_patch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.patchExport";
    let cut = write_dir(s, p)?;
    let Some(seq_id) = s.state.active_sequence else {
        return Err(bad(CMD, "open the cut's sequence first: a patch exports a Program frame"));
    };
    let seq = s.project.sequence(seq_id).ok_or_else(|| bad(CMD, "the active sequence is unavailable"))?;
    let (frame_w, frame_h) = (i64::from(seq.settings.width), i64::from(seq.settings.height));
    if frame_w < 1 || frame_h < 1 {
        return Err(bad(CMD, "the sequence has no frame size"));
    }
    let rect = rect_param(p, CMD, frame_w, frame_h)?;
    let rate = seq.settings.frame_rate;
    let start = rate.snap_nearest(tick_param(p, "startTick", CMD)?);
    let end = rate.snap_nearest(tick_param(p, "endTick", CMD)?);
    if start < Tick::ZERO || end <= start {
        return Err(bad(CMD, "endTick must be after startTick"));
    }
    if end > seq.duration() {
        return Err(bad(CMD, "the patch span ends after the sequence"));
    }
    let provider = s.media.full_res_provider(s.project.clone(), s.services.clone());
    let _ = filmcraft_media::pending::take();
    let opts = filmcraft_render::RenderOptions { scale: 1.0, captions: true, ..Default::default() };
    let img = filmcraft_render::render_sequence(&s.project, seq_id, start, opts, &provider);
    if filmcraft_media::pending::take() {
        return Err(crate::EngineError::Other("the frame is still loading; export it again in a moment".into()));
    }
    let (w, h) = (img.w, img.h);
    if w < 1 || h < 1 || i64::try_from(w).unwrap_or(i64::MAX) > frame_w || i64::try_from(h).unwrap_or(i64::MAX) > frame_h {
        return Err(bad(CMD, "the rendered frame does not match the sequence size"));
    }
    // One opaque white rectangle on opaque black: the mask every inpainting tool reads the same way.
    let mut mask = filmcraft_render::Image::filled(w, h, [0.0, 0.0, 0.0, 1.0]);
    let (rx, ry, rw, rh) = (
        usize::try_from(rect.0).unwrap_or(0),
        usize::try_from(rect.1).unwrap_or(0),
        usize::try_from(rect.2).unwrap_or(0),
        usize::try_from(rect.3).unwrap_or(0),
    );
    for row in ry..(ry + rh).min(h) {
        for col in rx..(rx + rw).min(w) {
            let at = (row * w + col) * 4;
            mask.px[at] = 1.0;
            mask.px[at + 1] = 1.0;
            mask.px[at + 2] = 1.0;
        }
    }
    let frame_bytes =
        filmcraft_export::still::encode(&img, filmcraft_export::still::StillFormat::Png, 8).map_err(|e| crate::EngineError::Other(e.to_string()))?;
    let mask_bytes =
        filmcraft_export::still::encode(&mask, filmcraft_export::still::StillFormat::Png, 8).map_err(|e| crate::EngineError::Other(e.to_string()))?;

    let now = now_ms();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let job_id = format!("patch_{now}_{nanos:x}");
    let dir = patches_dir(&cut).join(&job_id);
    if !s.services.export_in_memory() {
        std::fs::create_dir_all(&dir).map_err(|e| crate::EngineError::Other(format!("{}: {e}", dir.display())))?;
    }
    let write = |name: &str, bytes: &[u8]| -> Result<String> {
        let path = dir.join(name).to_string_lossy().into_owned();
        s.services.write_file(&path, bytes).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
        Ok(path)
    };
    let frame_path = write("frame.png", &frame_bytes)?;
    let mask_path = write("mask.png", &mask_bytes)?;
    let fps = sequence_fps(CMD, s)?;
    let sidecar = json!({
        "job": job_id,
        "createdMs": now,
        "startTick": start.0,
        "endTick": end.0,
        "startMs": fps.frame_to_ms(rate.frame_at(start)),
        "endMs": fps.frame_to_ms(rate.frame_at(end)),
        "frameWidth": w,
        "frameHeight": h,
        "rect": {"x": rect.0, "y": rect.1, "w": rect.2, "h": rect.3},
        "frameFile": "frame.png",
        "maskFile": "mask.png",
    });
    let sidecar_path = write("patch.json", serde_json::to_vec_pretty(&sidecar).map_err(|e| crate::EngineError::Other(e.to_string()))?.as_slice())?;
    s.toast(format!("Patch exported to {}", dir.display()));
    Ok(json!({
        "job": job_id,
        "dir": dir.to_string_lossy(),
        "frame": frame_path,
        "mask": mask_path,
        "sidecar": sidecar_path,
        "startTick": start.0,
        "endTick": end.0,
        "startMs": sidecar["startMs"],
        "endMs": sidecar["endMs"],
        "frameWidth": w,
        "frameHeight": h,
        "rect": sidecar["rect"],
    }))
}

/// List a cut's patch jobs, newest first. A cut with no patches directory lists none.
pub(crate) fn list_patches(s: &mut Session, p: &Value) -> Result<Value> {
    let _ = s;
    let cut = cut_dir(p)?;
    let root = patches_dir(&cut);
    let mut jobs = Vec::new();
    if root.is_dir()
        && let Ok(entries) = std::fs::read_dir(&root)
    {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Ok(bytes) = std::fs::read(dir.join("patch.json")) else { continue };
            let Ok(value) = serde_json::from_slice::<Value>(&bytes) else { continue };
            let Ok(job) = parse_job(&value, &dir) else { continue };
            jobs.push(json!({
                "job": job.id,
                "dir": dir.to_string_lossy(),
                "createdMs": job.created_ms,
                "startTick": job.start.0,
                "endTick": job.end.0,
                "frameWidth": job.frame_w,
                "frameHeight": job.frame_h,
                "rect": {"x": job.rect.0, "y": job.rect.1, "w": job.rect.2, "h": job.rect.3},
            }));
        }
    }
    jobs.sort_by(|a, b| b["createdMs"].as_i64().cmp(&a["createdMs"].as_i64()).then_with(|| b["job"].as_str().cmp(&a["job"].as_str())));
    Ok(json!({"patches": jobs}))
}

/// Import a patch result and place it over the main track for the job's span.
pub(crate) fn apply_patch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.patchApply";
    let cut = cut_dir(p)?;
    let Some(path) = p.get("path").and_then(Value::as_str).filter(|v| !v.trim().is_empty()) else {
        return Err(bad(CMD, "need path: the result file from the inpainting tool"));
    };
    let Some(seq_id) = s.state.active_sequence else {
        return Err(bad(CMD, "open the cut's sequence first: the result is placed on its timeline"));
    };
    let seq = s.project.sequence(seq_id).ok_or_else(|| bad(CMD, "the active sequence is unavailable"))?;
    let (frame_w, frame_h) = (i64::from(seq.settings.width), i64::from(seq.settings.height));
    let (job, rect, start, end) = match p.get("job").and_then(Value::as_str) {
        Some(id) => {
            let job = read_job(&cut, id)?;
            (Some(job.clone()), job.rect, job.start, job.end)
        }
        None => (None, rect_param(p, CMD, frame_w, frame_h)?, tick_param(p, "startTick", CMD)?, tick_param(p, "endTick", CMD)?),
    };
    if end <= start || start < Tick::ZERO {
        return Err(bad(CMD, "endTick must be after startTick"));
    }
    let imported = s.execute("file.import", json!({"paths": [path]}))?;
    let item = imported["items"].as_array().and_then(|a| a.first()).and_then(Value::as_u64).ok_or_else(|| bad(CMD, "the result did not import"))?;
    let placed =
        s.execute("timeline.place", json!({"item": item, "track": "new", "time": start.0, "duration": (end - start).0, "video": true, "audio": false}))?;
    let clip = placed["clips"].as_array().and_then(|a| a.first()).and_then(Value::as_u64).ok_or_else(|| bad(CMD, "the result was not placed"))?;
    let size = s.project.source_size(filmcraft_project::ItemId(item));
    let mut transform = Value::Null;
    let mut fit = "full-frame";
    if let Some((res_w, res_h)) = size
        && (i64::from(res_w), i64::from(res_h)) != (frame_w, frame_h)
    {
        // Fitted inside the rectangle (a crop result lands exactly on it): the Motion Position is
        // where the source's anchor (its centre, by default) sits in sequence pixels, and Scale is
        // a percentage of the source's own pixels.
        let scale = 100.0 * (rect.2 as f64 / res_w.max(1) as f64).min(rect.3 as f64 / res_h.max(1) as f64);
        let center = [rect.0 as f64 + rect.2 as f64 / 2.0, rect.1 as f64 + rect.3 as f64 / 2.0];
        s.execute("effects.setParam", json!({"clip": clip, "effect": "motion", "param": "position", "value": center}))?;
        s.execute("effects.setParam", json!({"clip": clip, "effect": "motion", "param": "scale", "value": scale}))?;
        transform = json!({"position": center, "scale": scale});
        fit = "contain";
    }
    s.toast("Patch result placed over the main track.".to_string());
    Ok(json!({
        "job": job.as_ref().map(|j| j.id.clone()),
        "item": item,
        "clip": clip,
        "startTick": start.0,
        "endTick": end.0,
        "resultSize": size.map(|(w, h)| json!([w, h])),
        "fit": fit,
        "transform": transform,
    }))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use filmcraft_media::{DemoScene, Generator, generators::GeneratorSource};
    use filmcraft_project::{ItemId, Label};
    use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick};
    use serde_json::json;

    use super::{apply_patch, export_patch, list_patches};
    use crate::Session;

    fn session() -> (Session, ItemId) {
        let mut s = Session::default();
        s.execute("file.newSequence", json!({"width":128,"height":72,"fps":24})).unwrap();
        let item = crate::demo::add_generator(
            Arc::make_mut(&mut s.project),
            &s.media,
            GeneratorSource::new(Generator::Demo(DemoScene::Aurora), 128, 72, FrameRate::FPS_24, Tick(5 * TICKS_PER_SECOND)),
            "Source clip",
            Label::Iris,
            None,
        );
        s.execute("timeline.place", json!({"item":item.0,"track":"V1"})).unwrap();
        (s, item)
    }

    fn cut_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!("warncraft-patch-{tag}-{nanos}"));
        let cut = root.join("cut");
        std::fs::create_dir_all(cut.join("review")).unwrap();
        cut
    }

    fn export_params(cut: &Path) -> serde_json::Value {
        json!({
            "cutDir": cut.to_str().unwrap(),
            "rect": {"x": 32, "y": 18, "w": 64, "h": 36},
            "startTick": FrameRate::FPS_24.tick_of(24).0,
            "endTick": FrameRate::FPS_24.tick_of(72).0,
        })
    }

    #[test]
    fn export_writes_frame_mask_and_sidecar_and_lists_the_job() {
        let (mut s, _) = session();
        let cut = cut_dir("export");
        assert_eq!(list_patches(&mut s, &json!({"cutDir": cut.to_str().unwrap()})).unwrap()["patches"], json!([]));
        let out = export_patch(&mut s, &export_params(&cut)).unwrap();
        let dir = PathBuf::from(out["dir"].as_str().unwrap());
        for name in ["frame.png", "mask.png", "patch.json"] {
            assert!(dir.join(name).is_file(), "{name} was written");
        }
        let frame = image::load_from_memory(&std::fs::read(dir.join("frame.png")).unwrap()).unwrap().to_rgba8();
        assert_eq!(frame.dimensions(), (128, 72));
        let mask = image::load_from_memory(&std::fs::read(dir.join("mask.png")).unwrap()).unwrap().to_rgba8();
        assert_eq!(mask.dimensions(), (128, 72));
        for (x, y) in [(0, 0), (31, 18), (32, 17), (96, 20), (127, 71)] {
            assert_eq!(mask.get_pixel(x, y).0, [0, 0, 0, 255], "outside the rect stays black at {x},{y}");
        }
        for (x, y) in [(32, 18), (95, 53), (64, 36)] {
            assert_eq!(mask.get_pixel(x, y).0, [255, 255, 255, 255], "inside the rect is white at {x},{y}");
        }
        let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("patch.json")).unwrap()).unwrap();
        assert_eq!(sidecar["rect"], json!({"x": 32, "y": 18, "w": 64, "h": 36}));
        assert_eq!(sidecar["frameWidth"], 128);
        assert!(sidecar["endTick"].as_i64().unwrap() > sidecar["startTick"].as_i64().unwrap());

        let listed = list_patches(&mut s, &json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        let jobs = listed["patches"].as_array().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["job"], out["job"]);
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    #[test]
    fn export_refuses_a_bad_rect_and_an_inverted_span_without_writing() {
        let (mut s, _) = session();
        let cut = cut_dir("refuse");
        for params in [
            json!({"cutDir": cut.to_str().unwrap(), "rect": {"x": 100, "y": 0, "w": 64, "h": 10}, "startTick": 0, "endTick": 24}),
            json!({"cutDir": cut.to_str().unwrap(), "rect": {"x": 0, "y": 0, "w": 0, "h": 10}, "startTick": 0, "endTick": 24}),
            json!({"cutDir": cut.to_str().unwrap(), "rect": {"x": 0, "y": 0, "w": 10, "h": 10}, "startTick": 24, "endTick": 24}),
            json!({"cutDir": cut.to_str().unwrap(), "startTick": 0, "endTick": 24}),
        ] {
            assert!(export_patch(&mut s, &params).is_err(), "{params}");
        }
        assert!(!cut.join("review/patches").exists(), "a refused export writes nothing");
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    #[test]
    fn apply_places_a_crop_result_on_the_rectangle_over_the_main_track() {
        let (mut s, _) = session();
        let cut = cut_dir("apply");
        let out = export_patch(&mut s, &export_params(&cut)).unwrap();
        let job = out["job"].as_str().unwrap().to_string();
        // A 64x36 crop result (the rectangle's own size), as a crop-and-inpaint tool returns.
        let result = cut.join("result.png");
        image::RgbaImage::from_pixel(64, 36, image::Rgba([200, 40, 40, 255])).save(&result).unwrap();
        let applied = s.execute("review.patchApply", json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": result.to_str().unwrap()})).unwrap();
        assert_eq!(applied["fit"], "contain");
        assert_eq!(applied["transform"]["position"], json!([64.0, 36.0]));
        assert_eq!(applied["transform"]["scale"], json!(100.0));
        let seq = s.active_sequence().unwrap();
        let top = &seq.video_tracks.last().expect("a video track").items;
        assert_eq!(top.len(), 1, "the result sits alone on the topmost track over V1");
        assert_eq!(seq.video_tracks[0].items.len(), 1, "the main track keeps its clip");
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].range().start, FrameRate::FPS_24.tick_of(24));
        assert_eq!(top[0].range().end(), FrameRate::FPS_24.tick_of(72));
        let _ = apply_patch;
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    #[test]
    fn apply_of_a_full_frame_result_needs_no_transform() {
        let (mut s, _) = session();
        let cut = cut_dir("full");
        let out = export_patch(&mut s, &export_params(&cut)).unwrap();
        let job = out["job"].as_str().unwrap().to_string();
        let result = cut.join("full.png");
        image::RgbaImage::from_pixel(128, 72, image::Rgba([40, 200, 40, 255])).save(&result).unwrap();
        let applied = apply_patch(&mut s, &json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": result.to_str().unwrap()})).unwrap();
        assert_eq!(applied["fit"], "full-frame");
        assert_eq!(applied["transform"], serde_json::Value::Null);
        assert!(
            s.active_sequence().unwrap().video_tracks.iter().any(|t| t.items.len() == 1 && t.items[0].range().start == FrameRate::FPS_24.tick_of(24)),
            "the result was placed at the job span"
        );
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }
}
