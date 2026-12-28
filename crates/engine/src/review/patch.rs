//! Patch and external-edit jobs (Steps 5–6): a Program frame or clip range, out and back.
//!
//! The reviewer marks a span, draws a rectangle on the Program monitor, and exports every frame
//! of the span (`frame_00000.png`, `frame_00001.png`, …; `frame.png` is the first of them) with
//! the rectangle as a white-on-black mask, into `<cut>/review/patches/patch_<startMs>-<endMs>/`
//! (plus `patch.json`). The folder is named by the span's timings, so one annotation always maps
//! to the same folder — for both export kinds and for re-exports, whose sidecar merges into the
//! existing one. A clip job instead
//! exports the whole span as a high-quality H.264 `range.mp4` (plus `frame.png`/`mask.png` at the
//! span start, for tools that want them). An external tool returns a result file; `review.patchApply`
//! imports it into the Project and places it on a new video track over the main track for the job's
//! span — with its audio on a new audio track when asked. A result exactly the rectangle's size is
//! positioned and scaled onto the rectangle; a full-frame result needs no transform; anything else
//! is fitted inside the rectangle. The export is a file round-trip only: no tool is contacted, and
//! a job whose result never arrives is just files.

use std::path::{Path, PathBuf};

use filmcraft_project::{ItemId, MediaRef, Project};
use filmcraft_time::{Tick, TimeRange};
use serde_json::{Value, json};

use crate::commands::bad;
use crate::review::{cut_dir, now_ms, sequence_fps, write_dir};
use crate::{Result, Session};

/// One exported patch or clip job, as written to and read back from its `patch.json` sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    id: String,
    dir: PathBuf,
    kind: String,
    start: Tick,
    end: Tick,
    frame_w: u32,
    frame_h: u32,
    rect: (i64, i64, i64, i64),
    created_ms: i64,
    /// The clip artifact's file name when the span was also exported as a clip range.
    range_file: Option<String>,
    /// How many per-frame PNGs the span was exported as, when it was.
    frame_count: Option<u64>,
    /// The imported result's file name inside the folder, when one was imported.
    result_file: Option<String>,
    /// Whether the imported result brought its audio onto the timeline.
    result_audio: bool,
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
        // Sidecars written before clip jobs existed name no kind: they are still patches.
        kind: job.get("kind").and_then(Value::as_str).unwrap_or("patch").to_string(),
        start: Tick(num("startTick")?),
        end: Tick(num("endTick")?),
        frame_w: u32::try_from(num("frameWidth")?).map_err(|_| bad_job("frameWidth"))?,
        frame_h: u32::try_from(num("frameHeight")?).map_err(|_| bad_job("frameHeight"))?,
        rect: (field("x")?, field("y")?, field("w")?, field("h")?),
        created_ms: job.get("createdMs").and_then(Value::as_i64).unwrap_or(0),
        range_file: job.get("rangeFile").and_then(Value::as_str).map(str::to_string),
        frame_count: job.get("frameCount").and_then(Value::as_u64),
        result_file: job.get("resultFile").and_then(Value::as_str).map(str::to_string),
        result_audio: job.get("resultAudio").and_then(Value::as_bool).unwrap_or(false),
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

/// Everything both exports need before rendering: the cut, sequence, rectangle, snapped span.
struct JobSetup {
    cut: PathBuf,
    seq_id: filmcraft_project::ItemId,
    rect: (i64, i64, i64, i64),
    rate: filmcraft_time::FrameRate,
    start: Tick,
    end: Tick,
}

fn job_setup(s: &Session, p: &Value, cmd: &str) -> Result<JobSetup> {
    let cut = write_dir(s, p)?;
    let Some(seq_id) = s.state.active_sequence else {
        return Err(bad(cmd, "open the cut's sequence first: a patch exports a Program frame"));
    };
    let seq = s.project.sequence(seq_id).ok_or_else(|| bad(cmd, "the active sequence is unavailable"))?;
    let (frame_w, frame_h) = (i64::from(seq.settings.width), i64::from(seq.settings.height));
    if frame_w < 1 || frame_h < 1 {
        return Err(bad(cmd, "the sequence has no frame size"));
    }
    let rect = rect_param(p, cmd, frame_w, frame_h)?;
    let rate = seq.settings.frame_rate;
    let start = rate.snap_nearest(tick_param(p, "startTick", cmd)?);
    let end = rate.snap_nearest(tick_param(p, "endTick", cmd)?);
    if start < Tick::ZERO || end <= start {
        return Err(bad(cmd, "endTick must be after startTick"));
    }
    if end > seq.duration() {
        return Err(bad(cmd, "the patch span ends after the sequence"));
    }
    Ok(JobSetup { cut, seq_id, rect, rate, start, end })
}

/// The job folder for a span: named by its timings (`patch_<startMs>-<endMs>`), so the same
/// annotation always lands in the same folder — Export frames, Export clip range and re-exports
/// alike — instead of a fresh timestamped folder per click.
fn job_dir(s: &Session, setup: &JobSetup) -> Result<(String, PathBuf)> {
    let fps = sequence_fps("review.patches", s)?;
    let start_ms = fps.frame_to_ms(setup.rate.frame_at(setup.start));
    let end_ms = fps.frame_to_ms(setup.rate.frame_at(setup.end));
    let job_id = format!("patch_{start_ms:06}-{end_ms:06}");
    let dir = patches_dir(&setup.cut).join(&job_id);
    if !s.services.export_in_memory() {
        std::fs::create_dir_all(&dir).map_err(|e| crate::EngineError::Other(format!("{}: {e}", dir.display())))?;
    }
    Ok((job_id, dir))
}

fn write_job_file(s: &Session, dir: &Path, name: &str, bytes: &[u8]) -> Result<String> {
    let path = dir.join(name).to_string_lossy().into_owned();
    s.services.write_file(&path, bytes).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
    Ok(path)
}

/// Render one Program frame of the job's sequence at `tick`, full size.
fn render_program_frame(
    s: &Session,
    provider: &dyn filmcraft_render::SourceProvider,
    setup: &JobSetup,
    tick: Tick,
    cmd: &str,
) -> Result<filmcraft_render::Image> {
    let _ = filmcraft_media::pending::take();
    let opts = filmcraft_render::RenderOptions { scale: 1.0, captions: true, ..Default::default() };
    let img = filmcraft_render::render_sequence(&s.project, setup.seq_id, tick, opts, provider);
    if filmcraft_media::pending::take() {
        return Err(crate::EngineError::Other("the frame is still loading; export it again in a moment".into()));
    }
    let (w, h) = (img.w, img.h);
    let (frame_w, frame_h) = (
        s.project.sequence(setup.seq_id).map_or(0, |q| i64::from(q.settings.width)),
        s.project.sequence(setup.seq_id).map_or(0, |q| i64::from(q.settings.height)),
    );
    if w < 1 || h < 1 || i64::try_from(w).unwrap_or(i64::MAX) > frame_w || i64::try_from(h).unwrap_or(i64::MAX) > frame_h {
        return Err(bad(cmd, "the rendered frame does not match the sequence size"));
    }
    Ok(img)
}

/// The rectangle mask over a `w`×`h` frame: one opaque white rectangle on opaque black, the mask
/// every inpainting tool reads the same way.
fn rect_mask(w: usize, h: usize, rect: (i64, i64, i64, i64)) -> filmcraft_render::Image {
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
    mask
}

/// Render the span-start frame and its rectangle mask (the still a clip job also carries).
fn start_frame_and_mask(s: &Session, setup: &JobSetup, cmd: &str) -> Result<(filmcraft_render::Image, filmcraft_render::Image)> {
    let provider = s.media.full_res_provider(s.project.clone(), s.services.clone());
    let img = render_program_frame(s, &provider, setup, setup.start, cmd)?;
    let mask = rect_mask(img.w, img.h, setup.rect);
    Ok((img, mask))
}

fn job_sidecar(s: &Session, setup: &JobSetup, kind: &str, job_id: &str, now: i64, size: (u32, u32), extra: Value) -> Result<Value> {
    let fps = sequence_fps("review.patches", s)?;
    let mut sidecar = json!({
        "job": job_id,
        "kind": kind,
        "createdMs": now,
        "startTick": setup.start.0,
        "endTick": setup.end.0,
        "startMs": fps.frame_to_ms(setup.rate.frame_at(setup.start)),
        "endMs": fps.frame_to_ms(setup.rate.frame_at(setup.end)),
        "frameWidth": size.0,
        "frameHeight": size.1,
        "rect": {"x": setup.rect.0, "y": setup.rect.1, "w": setup.rect.2, "h": setup.rect.3},
        "frameFile": "frame.png",
        "maskFile": "mask.png",
    });
    if let Some(extra) = extra.as_object() {
        for (k, v) in extra {
            sidecar[k] = v.clone();
        }
    }
    Ok(sidecar)
}

/// Merge a fresh sidecar into the folder's existing one (the same span exported again, or the
/// other export kind joining the same timing-named folder): fresh fields win, fields the fresh
/// sidecar does not carry (the other kind's artifact) survive, the original `createdMs` is kept,
/// `kind` follows the artifacts present, and the legacy `frames` count follows the PNG frames
/// when there are any, else the clip's frames.
fn merge_sidecar(dir: &Path, fresh: Value) -> Value {
    let mut merged: Value = std::fs::read(dir.join("patch.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_else(|| json!({}));
    let created = merged.get("createdMs").cloned();
    match (merged.as_object_mut(), fresh.as_object()) {
        (Some(m), Some(f)) => {
            for (k, v) in f {
                m.insert(k.clone(), v.clone());
            }
        }
        _ => merged = fresh.clone(),
    }
    if let Some(created) = created {
        merged["createdMs"] = created;
    }
    merged["frames"] = merged.get("frameCount").cloned().or_else(|| merged.get("rangeFrames").cloned()).unwrap_or(json!(0));
    merged["kind"] = json!(if merged.get("rangeFile").is_some() { "clip" } else { "patch" });
    merged
}

/// Export every frame of the span (`frame_00000.png`, `frame_00001.png`, …) with the first frame
/// also as `frame.png`, plus the `rect` mask, for an external per-frame edit. The folder is the
/// job's own `review/patches/<job>/`, created for the export.
pub(crate) fn export_patch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.patchExport";
    let setup = job_setup(s, p, CMD)?;
    let (job_id, dir) = job_dir(s, &setup)?;
    let now = now_ms();
    let provider = s.media.full_res_provider(s.project.clone(), s.services.clone());
    let (f0, f1) = (setup.rate.frame_at(setup.start), setup.rate.frame_at(setup.end));
    let mut first: Option<Vec<u8>> = None;
    let mut size = (0u32, 0u32);
    let mut frames: u64 = 0;
    for (i, f) in (f0..f1).enumerate() {
        let img = render_program_frame(s, &provider, &setup, setup.rate.tick_of(f), CMD)?;
        if i == 0 {
            size = (u32::try_from(img.w).unwrap_or(0), u32::try_from(img.h).unwrap_or(0));
        }
        let bytes =
            filmcraft_export::still::encode(&img, filmcraft_export::still::StillFormat::Png, 8).map_err(|e| crate::EngineError::Other(e.to_string()))?;
        if first.is_none() {
            first = Some(bytes.clone());
        }
        write_job_file(s, &dir, &format!("frame_{i:05}.png"), &bytes)?;
        frames += 1;
    }
    let Some(first) = first else {
        return Err(bad(CMD, "the patch span contains no frames"));
    };
    let mask_bytes = filmcraft_export::still::encode(&rect_mask(size.0 as usize, size.1 as usize, setup.rect), filmcraft_export::still::StillFormat::Png, 8)
        .map_err(|e| crate::EngineError::Other(e.to_string()))?;

    let frame_path = write_job_file(s, &dir, "frame.png", &first)?;
    let mask_path = write_job_file(s, &dir, "mask.png", &mask_bytes)?;
    let sidecar = merge_sidecar(&dir, job_sidecar(s, &setup, "patch", &job_id, now, size, json!({"frameCount": frames, "framePattern": "frame_%05d.png"}))?);
    let sidecar_path =
        write_job_file(s, &dir, "patch.json", serde_json::to_vec_pretty(&sidecar).map_err(|e| crate::EngineError::Other(e.to_string()))?.as_slice())?;
    s.toast(format!("Patch frames exported to {}", dir.display()));
    Ok(json!({
        "job": job_id,
        "kind": "patch",
        "dir": dir.to_string_lossy(),
        "frame": frame_path,
        "mask": mask_path,
        "sidecar": sidecar_path,
        "frames": frames,
        "framePattern": "frame_%05d.png",
        "startTick": setup.start.0,
        "endTick": setup.end.0,
        "startMs": sidecar["startMs"],
        "endMs": sidecar["endMs"],
        "frameWidth": size.0,
        "frameHeight": size.1,
        "rect": sidecar["rect"],
    }))
}

/// Export the whole span as a high-quality H.264 clip (`range.mp4`) for an external edit, plus
/// the span-start frame and rectangle mask. The returned file is placed back by `review.patchApply`.
pub(crate) fn export_clip(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.clipExport";
    let setup = job_setup(s, p, CMD)?;
    let (img, mask) = start_frame_and_mask(s, &setup, CMD)?;
    let frame_bytes =
        filmcraft_export::still::encode(&img, filmcraft_export::still::StillFormat::Png, 8).map_err(|e| crate::EngineError::Other(e.to_string()))?;
    let mask_bytes =
        filmcraft_export::still::encode(&mask, filmcraft_export::still::StillFormat::Png, 8).map_err(|e| crate::EngineError::Other(e.to_string()))?;

    let (job_id, dir) = job_dir(s, &setup)?;
    let now = now_ms();
    if s.services.export_in_memory() {
        return Err(bad(CMD, "clip export needs a filesystem: this session writes exports in memory"));
    }
    // Audio rides along by default; `audio: false` is the caller's explicit opt-out.
    let include_audio = match p.get("audio") {
        None => true,
        Some(v) => v.as_bool().ok_or_else(|| bad(CMD, "audio must be a boolean"))?,
    };
    let range_path = dir.join("range.mp4").to_string_lossy().into_owned();
    let settings = filmcraft_export::ExportSettings {
        format: filmcraft_export::Format::H264,
        path: range_path.clone(),
        range: Some(filmcraft_time::TimeRange::new(setup.start, setup.end - setup.start)),
        scale: 1.0,
        include_audio,
        bitrate_mode: filmcraft_export::BitrateMode::Crf,
        crf: 8.0,
        ..filmcraft_export::ExportSettings::default()
    };
    let provider = s.media.full_res_provider(s.project.clone(), s.services.clone());
    let _ = filmcraft_media::pending::take();
    let report = filmcraft_export::export(&s.project, setup.seq_id, &settings, &provider, &filmcraft_export::Progress::default())
        .map_err(|e| crate::EngineError::Other(e.to_string()))?;
    if filmcraft_media::pending::take() {
        return Err(crate::EngineError::Other("the clip is still loading; export it again in a moment".into()));
    }
    let frame_path = write_job_file(s, &dir, "frame.png", &frame_bytes)?;
    let mask_path = write_job_file(s, &dir, "mask.png", &mask_bytes)?;
    let sidecar = merge_sidecar(
        &dir,
        job_sidecar(
            s,
            &setup,
            "clip",
            &job_id,
            now,
            (u32::try_from(img.w).unwrap_or(0), u32::try_from(img.h).unwrap_or(0)),
            json!({"rangeFile": "range.mp4", "rangeFrames": report.frames, "audio": include_audio}),
        )?,
    );
    let sidecar_path =
        write_job_file(s, &dir, "patch.json", serde_json::to_vec_pretty(&sidecar).map_err(|e| crate::EngineError::Other(e.to_string()))?.as_slice())?;
    s.toast(format!("Clip exported to {}", dir.display()));
    Ok(json!({
        "job": job_id,
        "kind": "clip",
        "dir": dir.to_string_lossy(),
        "range": range_path,
        "frame": frame_path,
        "mask": mask_path,
        "sidecar": sidecar_path,
        "frames": report.frames,
        "audio": include_audio,
        "startTick": setup.start.0,
        "endTick": setup.end.0,
        "startMs": sidecar["startMs"],
        "endMs": sidecar["endMs"],
        "frameWidth": img.w,
        "frameHeight": img.h,
        "rect": sidecar["rect"],
    }))
}

/// Every patch job folder under a cut, newest first. A cut with no patches directory has none.
fn jobs_in(cut: &Path) -> Vec<Job> {
    let root = patches_dir(cut);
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
            jobs.push(job);
        }
    }
    jobs.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then_with(|| b.id.cmp(&a.id)));
    jobs
}

/// List a cut's patch jobs, newest first. A cut with no patches directory lists none.
pub(crate) fn list_patches(s: &mut Session, p: &Value) -> Result<Value> {
    let _ = s;
    let cut = cut_dir(p)?;
    let jobs: Vec<Value> = jobs_in(&cut)
        .iter()
        .map(|job| {
            json!({
                "job": job.id,
                "kind": job.kind,
                "dir": job.dir.to_string_lossy(),
                "createdMs": job.created_ms,
                "startTick": job.start.0,
                "endTick": job.end.0,
                "frameWidth": job.frame_w,
                "frameHeight": job.frame_h,
                "rect": {"x": job.rect.0, "y": job.rect.1, "w": job.rect.2, "h": job.rect.3},
                "rangeFile": job.range_file,
                "frameCount": job.frame_count,
                "resultFile": job.result_file,
                "resultAudio": job.result_audio,
            })
        })
        .collect();
    Ok(json!({"patches": jobs}))
}

/// Copy a picked result file into the job folder it belongs to (as `result<ext>`, suffixed on
/// collision; a file already there under that name is used in place) and return the copy's path,
/// its file name, and whether a copy was made. The episode then carries its patch results with it
/// instead of referencing wherever the external tool left the file.
fn copy_result_into_job(s: &Session, dir: &Path, source: &str, cmd: &str) -> Result<(String, String, bool)> {
    let ext = Path::new(source).extension().and_then(|e| e.to_str()).unwrap_or("");
    let name_for = |n: u64| {
        if ext.is_empty() {
            if n == 0 { "result".to_string() } else { format!("result_{n}") }
        } else if n == 0 {
            format!("result.{ext}")
        } else {
            format!("result_{n}.{ext}")
        }
    };
    let source_path = Path::new(source);
    let source_canon = source_path.canonicalize().ok();
    let mut n = 0u64;
    let (dest, already) = loop {
        let candidate = dir.join(name_for(n));
        match candidate.canonicalize() {
            // The picked file already is the copy in the job folder: use it where it lies.
            Ok(canon) if source_canon.as_ref() == Some(&canon) => break (candidate, true),
            Ok(_) => n += 1,
            Err(_) => break (candidate, false),
        }
    };
    let name = name_for(n);
    if already {
        return Ok((dest.to_string_lossy().into_owned(), name, false));
    }
    if s.services.export_in_memory() {
        let bytes = s.services.read_file(source).map_err(|e| bad(cmd, format!("could not read the result {source}: {e}")))?;
        let written = write_job_file(s, dir, &name, &bytes)?;
        Ok((written, name, true))
    } else {
        std::fs::copy(source_path, &dest).map_err(|e| bad(cmd, format!("could not copy the result into {}: {e}", dir.display())))?;
        Ok((dest.to_string_lossy().into_owned(), name, true))
    }
}

/// The on-disk path a media item was imported from, when it is a file item.
fn media_file_path(project: &Project, item: ItemId) -> Option<PathBuf> {
    match project.item(item).map(|pi| &pi.kind) {
        Some(filmcraft_project::ItemKind::Media(m)) => match &m.media {
            MediaRef::File { path } => Some(PathBuf::from(path)),
            MediaRef::Generator(_) => None,
        },
        _ => None,
    }
}

/// The clips in `seq_id` that play the file at `result_path` over `[start, end]`: how an imported
/// patch result is found again on a reopened timeline, by its copied file in the job folder.
fn placed_result_clips(project: &Project, seq_id: ItemId, result_path: &Path, start: Tick, end: Tick) -> Vec<filmcraft_project::ClipId> {
    let Some(seq) = project.sequence(seq_id) else { return Vec::new() };
    let normalize = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let target = normalize(result_path);
    let span = TimeRange::from_bounds(start, end);
    let mut out = Vec::new();
    for tr in seq.all_tracks() {
        for item in &tr.items {
            if item.range().overlaps(&span)
                && let Some(path) = media_file_path(project, item.item)
                && normalize(&path) == target
            {
                out.push(item.id);
            }
        }
    }
    out
}

/// Delete a placed result's clips from the active sequence (one undo step). Returns how many
/// clips were removed; the empty tracks they sat on are left for the user to delete.
fn remove_result_clips(s: &mut Session, seq_id: ItemId, result_path: &Path, start: Tick, end: Tick) -> Result<usize> {
    let clips = placed_result_clips(&s.project, seq_id, result_path, start, end);
    if clips.is_empty() {
        return Ok(0);
    }
    let removed = s.edit_sequence("Remove patch result", |q, _ctx, _| Ok(filmcraft_edit::delete_items(q, &clips)))?;
    Ok(removed)
}

/// Mutate a job folder's `patch.json` in place (best-effort: a sidecar that cannot be read is
/// left alone rather than clobbered).
fn edit_sidecar(s: &Session, dir: &Path, mutate: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Result<()> {
    let path = dir.join("patch.json");
    let Ok(bytes) = s.services.read_file(&path.to_string_lossy()) else { return Ok(()) };
    let Ok(mut sidecar) = serde_json::from_slice::<Value>(&bytes) else { return Ok(()) };
    let Some(map) = sidecar.as_object_mut() else { return Ok(()) };
    mutate(map);
    let bytes = serde_json::to_vec_pretty(&sidecar).map_err(|e| crate::EngineError::Other(e.to_string()))?;
    write_job_file(s, dir, "patch.json", &bytes)?;
    Ok(())
}

/// Place an imported result item over `[start, end]` on a new video track (and a new audio track
/// when `audio`), fitting it into `rect` when its size differs from the frame. Returns the placed
/// video clip, the audio clip when placed, the fit kind, and the transform when fitted.
#[allow(clippy::too_many_arguments)]
fn place_result(
    s: &mut Session,
    item: u64,
    rect: (i64, i64, i64, i64),
    start: Tick,
    end: Tick,
    audio: bool,
    frame_w: i64,
    frame_h: i64,
    cmd: &str,
) -> Result<(u64, Option<u64>, &'static str, Value)> {
    let span = end - start;
    let mut place = json!({"item": item, "track": "new", "time": start.0, "duration": span.0, "video": true, "audio": audio});
    if audio {
        place["audioTrack"] = json!("new");
    }
    let placed = s.execute("timeline.place", place)?;
    let clips: Vec<u64> = placed["clips"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
    let clip = *clips.first().ok_or_else(|| bad(cmd, "the result was not placed"))?;
    let size = s.project.source_size(ItemId(item));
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
    Ok((clip, clips.get(1).copied(), fit, transform))
}

/// Import a patch or clip result and place it over the main track for the job's span. The result
/// goes on a new video track; its audio follows onto a new audio track only when `audio` is true
/// (the still flow's default stays off). A result longer than the span is trimmed to it; a shorter
/// one holds its last frame to the span end (the placement duration), reported as `shorter`. When
/// the result belongs to a job, it is first copied into the job folder (`result<ext>`) and the
/// copy is imported, so the episode folder carries it; re-applying replaces the previously
/// placed result instead of stacking another beside it. `(job, rect, start, end)` with no job
/// imports the picked file where it lies.
pub(crate) fn apply_patch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.patchApply";
    let cut = cut_dir(p)?;
    let Some(path) = p.get("path").and_then(Value::as_str).filter(|v| !v.trim().is_empty()) else {
        return Err(bad(CMD, "need path: the result file from the inpainting tool"));
    };
    let audio = match p.get("audio") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(CMD, "audio must be a boolean"))?,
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
    // A job's result is copied into its folder first, so the episode carries it with the span.
    let (dest_path, result_file, result_copied) = match &job {
        Some(job) => copy_result_into_job(s, &job.dir, path, CMD)?,
        None => (path.to_string(), Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), false),
    };
    // Re-applying (Change result) replaces the previously placed result instead of stacking
    // another copy beside it: take the old placed clips off before the new one goes on.
    if let Some(job) = &job
        && let Some(previous) = &job.result_file
    {
        remove_result_clips(s, seq_id, &job.dir.join(previous), start, end)?;
    }
    let imported = s.execute("file.import", json!({"paths": [dest_path]}))?;
    let item = imported["items"].as_array().and_then(|a| a.first()).and_then(Value::as_u64).ok_or_else(|| bad(CMD, "the result did not import"))?;
    let item_id = ItemId(item);
    let span = end - start;
    let result_len = s
        .project
        .item(item_id)
        .map(|pi| match &pi.kind {
            filmcraft_project::ItemKind::Media(m) if matches!(m.info.kind, filmcraft_media::MediaKind::Still) => pi.frame_rate().frame_duration(),
            _ => pi.duration(),
        })
        .unwrap_or(span);
    let shorter = result_len < span;
    let (clip, audio_clip, fit, transform) = place_result(s, item, rect, start, end, audio, frame_w, frame_h, CMD)?;
    let size = s.project.source_size(item_id);
    // Record the copied result in the job's sidecar, so the folder says what it now holds.
    if let Some(job) = &job {
        edit_sidecar(s, &job.dir, |m| {
            m.insert("resultFile".to_string(), json!(result_file.clone()));
            m.insert("resultAudio".to_string(), json!(audio));
        })?;
    }
    s.toast("Patch result placed over the main track.".to_string());
    Ok(json!({
        "job": job.as_ref().map(|j| j.id.clone()),
        "kind": job.as_ref().map(|j| j.kind.clone()),
        "item": item,
        "clip": clip,
        "audioClip": audio_clip,
        "startTick": start.0,
        "endTick": end.0,
        "resultSize": size.map(|(w, h)| json!([w, h])),
        "resultTicks": result_len.0,
        "shorter": shorter,
        "fit": fit,
        "transform": transform,
        "resultFile": result_file,
        "resultCopied": result_copied,
        "resultAudio": audio,
    }))
}

/// Re-place every imported patch result of a cut onto the active sequence: for each job whose
/// sidecar names a `resultFile` still in its folder and not already placed over its span, import
/// the copy and place it as `review.patchApply` did (audio when the sidecar recorded it). This
/// is what makes patch results survive close/reopen like annotations do — they reload from the
/// cut folder when the cut's sequence is loaded, instead of living only in the saved project.
pub(crate) fn restore_patch_results(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.patchRestore";
    let cut = cut_dir(p)?;
    let Some(seq_id) = s.state.active_sequence else {
        return Err(bad(CMD, "open the cut's sequence first: patch results are placed on its timeline"));
    };
    let seq = s.project.sequence(seq_id).ok_or_else(|| bad(CMD, "the active sequence is unavailable"))?;
    let (frame_w, frame_h) = (i64::from(seq.settings.width), i64::from(seq.settings.height));
    let mut restored: Vec<String> = Vec::new();
    let mut skipped = 0usize;
    for job in jobs_in(&cut) {
        let Some(result_file) = &job.result_file else { continue };
        let result_path = job.dir.join(result_file);
        if !result_path.is_file() || !placed_result_clips(&s.project, seq_id, &result_path, job.start, job.end).is_empty() {
            skipped += 1;
            continue;
        }
        let imported = s.execute("file.import", json!({"paths": [result_path.to_string_lossy()]}))?;
        let Some(item) = imported["items"].as_array().and_then(|a| a.first()).and_then(Value::as_u64) else {
            skipped += 1;
            continue;
        };
        place_result(s, item, job.rect, job.start, job.end, job.result_audio, frame_w, frame_h, CMD)?;
        restored.push(job.id.clone());
    }
    Ok(json!({"restored": restored.len(), "skipped": skipped, "jobs": restored}))
}

/// Take a job's imported result back off the timeline and forget it in the sidecar (the copied
/// file stays in the job folder, so re-importing it later is still one pick). With no sequence
/// open the timeline part has nothing to remove and only the record is cleared.
pub(crate) fn remove_patch_result(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.patchRemove";
    let cut = cut_dir(p)?;
    let Some(id) = p.get("job").and_then(Value::as_str).filter(|v| !v.trim().is_empty()) else {
        return Err(bad(CMD, "need job"));
    };
    let job = read_job(&cut, id)?;
    let Some(result_file) = job.result_file.clone() else {
        return Err(bad(CMD, format!("patch job {id} has no imported result")));
    };
    let mut removed = 0;
    if let Some(seq_id) = s.state.active_sequence {
        removed = remove_result_clips(s, seq_id, &job.dir.join(&result_file), job.start, job.end)?;
    }
    edit_sidecar(s, &job.dir, |m| {
        m.remove("resultFile");
        m.remove("resultAudio");
    })?;
    s.toast("Patch result removed.".to_string());
    Ok(json!({"job": id, "removed": removed, "resultFile": result_file}))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use filmcraft_media::{DemoScene, Generator, generators::GeneratorSource};
    use filmcraft_project::{ItemId, Label};
    use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick};
    use serde_json::json;

    use super::{apply_patch, export_clip, export_patch, list_patches};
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
        assert_eq!(out["job"], "patch_001000-003000", "the folder is named by the span's timings: {out}");
        let dir = PathBuf::from(out["dir"].as_str().unwrap());
        for name in ["frame.png", "mask.png", "patch.json"] {
            assert!(dir.join(name).is_file(), "{name} was written");
        }
        let frame = image::load_from_memory(&std::fs::read(dir.join("frame.png")).unwrap()).unwrap().to_rgba8();
        assert_eq!(frame.dimensions(), (128, 72));
        // Every frame of the span (24..72 at 24 fps) is written, numbered from 00000.
        assert_eq!(out["frames"], 48, "{out}");
        assert_eq!(out["framePattern"], "frame_%05d.png", "{out}");
        for i in [0, 1, 47] {
            assert!(dir.join(format!("frame_{i:05}.png")).is_file(), "frame {i} was written");
        }
        assert!(!dir.join("frame_00048.png").exists(), "no frame past the span end");
        let mask = image::load_from_memory(&std::fs::read(dir.join("mask.png")).unwrap()).unwrap().to_rgba8();
        assert_eq!(mask.dimensions(), (128, 72));
        for (x, y) in [(0, 0), (31, 18), (32, 17), (96, 20), (127, 71)] {
            assert_eq!(mask.get_pixel(x, y).0, [0, 0, 0, 255], "outside the rect stays black at {x},{y}");
        }
        for (x, y) in [(32, 18), (95, 53), (64, 36)] {
            assert_eq!(mask.get_pixel(x, y).0, [255, 255, 255, 255], "inside the rect is white at {x},{y}");
        }
        let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("patch.json")).unwrap()).unwrap();
        assert_eq!(sidecar["frames"], 48);
        assert_eq!(sidecar["framePattern"], "frame_%05d.png");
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
        // The result was copied into the job folder and the copy is what got placed.
        assert_eq!(applied["resultFile"], "result.png", "{applied}");
        assert_eq!(applied["resultCopied"], true, "{applied}");
        let job_dir = PathBuf::from(out["dir"].as_str().unwrap());
        assert!(job_dir.join("result.png").is_file(), "the episode folder now carries the result");
        let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(job_dir.join("patch.json")).unwrap()).unwrap();
        assert_eq!(sidecar["resultFile"], "result.png", "{sidecar}");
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
    fn export_clip_writes_range_and_sidecar_and_lists_the_kind() {
        let (mut s, _) = session();
        let cut = cut_dir("clip");
        let out = export_clip(&mut s, &export_params(&cut)).unwrap();
        assert_eq!(out["kind"], "clip");
        let dir = PathBuf::from(out["dir"].as_str().unwrap());
        for name in ["range.mp4", "frame.png", "mask.png", "patch.json"] {
            assert!(dir.join(name).is_file(), "{name} was written");
        }
        let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("patch.json")).unwrap()).unwrap();
        assert_eq!(sidecar["kind"], "clip");
        assert_eq!(sidecar["rangeFile"], "range.mp4");
        assert_eq!(sidecar["frames"], out["frames"]);
        assert_eq!(sidecar["rangeFrames"], out["frames"]);
        assert!(out["frames"].as_u64().unwrap() >= 48, "two seconds at 24 fps: {}", out["frames"]);
        let listed = list_patches(&mut s, &json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        let jobs = listed["patches"].as_array().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["kind"], "clip");
        // Audio rides along by default, and the sidecar says so.
        assert_eq!(out["audio"], true, "{out}");
        assert_eq!(sidecar["audio"], true, "{sidecar}");
        let has_audio = |s: &mut Session, path: &Path| {
            let imported = s.execute("file.import", json!({"paths": [path.to_str().unwrap()]})).unwrap();
            let item = ItemId(imported["items"][0].as_u64().unwrap());
            matches!(s.project.item(item).map(|pi| &pi.kind), Some(filmcraft_project::ItemKind::Media(m)) if m.info.audio().is_some())
        };
        assert!(has_audio(&mut s, &dir.join("range.mp4")), "the exported range carries an audio stream");
        // …and `audio: false` is an explicit opt-out, not a silent default.
        let mut silent_params = export_params(&cut);
        silent_params["audio"] = json!(false);
        let silent = export_clip(&mut s, &silent_params).unwrap();
        assert_eq!(silent["audio"], false, "{silent}");
        let silent_dir = PathBuf::from(silent["dir"].as_str().unwrap());
        assert!(!has_audio(&mut s, &silent_dir.join("range.mp4")), "audio: false exports no audio stream");
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    #[test]
    fn both_exports_of_a_span_share_one_timing_named_folder() {
        let (mut s, _) = session();
        let cut = cut_dir("shared");
        let frames_out = export_patch(&mut s, &export_params(&cut)).unwrap();
        let clip_out = export_clip(&mut s, &export_params(&cut)).unwrap();
        assert_eq!(frames_out["job"], "patch_001000-003000", "{frames_out}");
        assert_eq!(clip_out["job"], frames_out["job"], "one annotation, one folder: {clip_out}");
        assert_eq!(clip_out["dir"], frames_out["dir"], "{clip_out}");
        let dir = PathBuf::from(frames_out["dir"].as_str().unwrap());
        assert!(dir.join("frame_00047.png").is_file(), "the frames survived the clip export");
        assert!(dir.join("range.mp4").is_file(), "the clip sits beside the frames");
        let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("patch.json")).unwrap()).unwrap();
        assert_eq!(sidecar["kind"], "clip", "both artifacts present: {sidecar}");
        assert_eq!(sidecar["frameCount"], 48, "{sidecar}");
        assert_eq!(sidecar["rangeFrames"], clip_out["frames"], "{sidecar}");
        assert_eq!(sidecar["frames"], 48, "the legacy count follows the PNG frames: {sidecar}");
        // Re-exporting either kind reuses the folder instead of minting a new one.
        let again = export_patch(&mut s, &export_params(&cut)).unwrap();
        assert_eq!(again["job"], frames_out["job"], "{again}");
        let listed = list_patches(&mut s, &json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        let jobs = listed["patches"].as_array().unwrap();
        assert_eq!(jobs.len(), 1, "still one job for the span: {jobs:?}");
        assert_eq!(jobs[0]["rangeFile"], "range.mp4", "{jobs:?}");
        assert_eq!(jobs[0]["frameCount"], 48, "{jobs:?}");
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    #[test]
    fn apply_a_video_result_with_its_audio_places_both_on_new_tracks() {
        let (mut s, _) = session();
        let cut = cut_dir("clipapply");
        let out = export_clip(&mut s, &export_params(&cut)).unwrap();
        let job = out["job"].as_str().unwrap().to_string();
        // The exported range itself stands in for an external edit's return (same size, 2 s).
        let applied =
            apply_patch(&mut s, &json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": out["range"].as_str().unwrap(), "audio": true})).unwrap();
        assert_eq!(applied["kind"], "clip");
        assert_eq!(applied["fit"], "full-frame");
        assert_eq!(applied["shorter"], false);
        assert!(applied["audioClip"].as_u64().is_some(), "the audio landed on its own clip: {applied}");
        let seq = s.active_sequence().unwrap();
        assert_eq!(seq.video_tracks.last().unwrap().items.len(), 1, "the edited clip sits on a new top track");
        assert_eq!(seq.video_tracks.last().unwrap().items[0].range().start, FrameRate::FPS_24.tick_of(24));
        assert_eq!(seq.video_tracks.last().unwrap().items[0].range().end(), FrameRate::FPS_24.tick_of(72));
        assert!(seq.audio_tracks.iter().any(|t| t.items.len() == 1), "its audio sits on a new audio track");
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    #[test]
    fn apply_uses_a_result_already_in_the_job_folder_and_suffixes_collisions() {
        let (mut s, _) = session();
        let cut = cut_dir("copy");
        let out = export_patch(&mut s, &export_params(&cut)).unwrap();
        let job = out["job"].as_str().unwrap().to_string();
        let dir = PathBuf::from(out["dir"].as_str().unwrap());
        // Already in the job folder under the copy name: used in place, nothing copied.
        let in_place = dir.join("result.png");
        image::RgbaImage::from_pixel(128, 72, image::Rgba([200, 40, 40, 255])).save(&in_place).unwrap();
        let applied = s.execute("review.patchApply", json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": in_place.to_str().unwrap()})).unwrap();
        assert_eq!(applied["resultCopied"], false, "{applied}");
        assert_eq!(applied["resultFile"], "result.png", "{applied}");
        assert!(!dir.join("result_1.png").exists());
        // A same-named result from elsewhere collides, so it lands as result_1.png.
        let elsewhere = cut.join("result.png");
        image::RgbaImage::from_pixel(128, 72, image::Rgba([40, 200, 40, 255])).save(&elsewhere).unwrap();
        let applied = s.execute("review.patchApply", json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": elsewhere.to_str().unwrap()})).unwrap();
        assert_eq!(applied["resultCopied"], true, "{applied}");
        assert_eq!(applied["resultFile"], "result_1.png", "{applied}");
        assert!(dir.join("result_1.png").is_file());
        let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("patch.json")).unwrap()).unwrap();
        assert_eq!(sidecar["resultFile"], "result_1.png", "{sidecar}");
        // Changing the result replaced the first placement instead of stacking beside it.
        assert_eq!(clips_from(&s, &dir), 1, "only the latest result is placed");
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    /// How many clips in the active sequence play media from inside `dir` (a patch job folder).
    fn clips_from(s: &Session, dir: &Path) -> usize {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        s.active_sequence()
            .unwrap()
            .all_tracks()
            .flat_map(|t| &t.items)
            .filter(|item| {
                matches!(s.project.item(item.item).map(|pi| &pi.kind), Some(filmcraft_project::ItemKind::Media(m)) if matches!(&m.media, filmcraft_project::MediaRef::File { path } if Path::new(path).canonicalize().unwrap_or_else(|_| PathBuf::from(path)).starts_with(&dir)))
            })
            .count()
    }

    #[test]
    fn restore_replaces_imported_results_on_a_fresh_sequence_and_remove_takes_them_off() {
        let (mut s, _) = session();
        let cut = cut_dir("restore");
        let out = export_patch(&mut s, &export_params(&cut)).unwrap();
        let job = out["job"].as_str().unwrap().to_string();
        let dir = PathBuf::from(out["dir"].as_str().unwrap());
        let result = cut.join("result.png");
        image::RgbaImage::from_pixel(128, 72, image::Rgba([200, 40, 40, 255])).save(&result).unwrap();
        s.execute("review.patchApply", json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": result.to_str().unwrap()})).unwrap();
        assert_eq!(clips_from(&s, &dir), 1, "the result is placed");

        // Reopen: a fresh sequence (what Load video makes) has no patch clips yet, and restore
        // puts the imported result back from the job folder, like annotations reload.
        s.execute("file.newSequence", json!({"name": "Reopen", "width": 128, "height": 72, "fps": 24})).unwrap();
        assert_eq!(clips_from(&s, &dir), 0, "a fresh sequence starts without patch clips");
        let restored = s.execute("review.patchRestore", json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        assert_eq!(restored["restored"], 1, "{restored}");
        assert_eq!(clips_from(&s, &dir), 1, "the result is back on the timeline");
        let again = s.execute("review.patchRestore", json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        assert_eq!(again["restored"], 0, "already placed is not placed twice: {again}");

        // Remove takes the placed clips off and forgets the result in the sidecar.
        let removed = s.execute("review.patchRemove", json!({"cutDir": cut.to_str().unwrap(), "job": job})).unwrap();
        assert_eq!(removed["removed"], 1, "{removed}");
        assert_eq!(clips_from(&s, &dir), 0, "no placed clips remain");
        let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("patch.json")).unwrap()).unwrap();
        assert!(sidecar.get("resultFile").is_none(), "the sidecar no longer names a result: {sidecar}");
        let restored = s.execute("review.patchRestore", json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        assert_eq!(restored["restored"], 0, "a removed result does not come back: {restored}");
        std::fs::remove_dir_all(cut.parent().unwrap()).unwrap();
    }

    #[test]
    fn apply_reports_a_result_shorter_than_the_span() {
        let (mut s, _) = session();
        let cut = cut_dir("short");
        let out = export_patch(&mut s, &export_params(&cut)).unwrap();
        let job = out["job"].as_str().unwrap().to_string();
        let result = cut.join("short.png");
        image::RgbaImage::from_pixel(128, 72, image::Rgba([40, 200, 40, 255])).save(&result).unwrap();
        let applied = apply_patch(&mut s, &json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": result.to_str().unwrap(), "audio": "yes"})).unwrap_err();
        assert!(applied.to_string().contains("audio"), "{applied}");
        let applied = apply_patch(&mut s, &json!({"cutDir": cut.to_str().unwrap(), "job": job, "path": result.to_str().unwrap()})).unwrap();
        assert_eq!(applied["shorter"], true, "a still holds for the span, and says so: {applied}");
        assert!(
            s.active_sequence().unwrap().audio_tracks.iter().all(|t| t.items.is_empty() || t.items[0].range().start == Tick::ZERO),
            "no audio track was added by default"
        );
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
