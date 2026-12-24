//! Add an episode to a library and run the external Warnwatch pipeline on it.
//!
//! Ingest follows Warnwatch's `video_add` rules: a slugified folder under the library root, the
//! video linked/copied/moved in last (so a failure can never delete the only copy with the
//! half-made folder), and an optional subtitle copied first. Processing is a background
//! `pipeline.py run` subprocess parsed as JSON lines, one job at a time, with cancellation — the
//! same shape as `peaks`/`shots`, scaled up to the whole pipeline. Nothing here writes outside
//! the library root or the caller's explicit automation write root.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use web_time::Instant;

use crate::commands::bad;
use crate::{Result, Session};

const VIDEO_EXTS: &[&str] = &["mkv", "mp4", "webm", "mov", "m4v", "avi"];
const STAGES: &[&str] = &["asr", "subs", "rebuild", "locate", "vision"];
const SCRATCH_DIRS: &[&str] = &[
    "frames",
    "fc",
    "dm",
    "merged",
    "novad-turbo",
    "runs",
    "audio",
    "review",
    "derived",
    "wordlists",
    "docs",
    "backups",
    "tmp",
    "temp",
    "spk",
    "scripts",
    "target",
    "node_modules",
    "__pycache__",
    "venv",
    ".venv",
];

#[derive(Clone, Debug, Default)]
pub struct PipelineProgress {
    pub running: bool,
    pub cut: String,
    pub stage: String,
    pub message: String,
    pub pct: f64,
    pub elapsed_ms: i64,
    pub code: Option<i64>,
    pub ok: Option<bool>,
    /// Set when this job's completion has not been consumed by the UI yet (Library rescan hook).
    pub finished_unseen: bool,
}

#[derive(Default)]
pub struct PipelineJob {
    pub state: Arc<Mutex<PipelineProgress>>,
    pub cancel: Arc<AtomicBool>,
    pub child: Arc<Mutex<Option<Child>>>,
}

fn lock(job: &PipelineJob) -> std::sync::MutexGuard<'_, PipelineProgress> {
    job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

/// The folder name for a new cut: lower-case letters and digits, every other run becomes one `-`.
pub fn slugify_id(name: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.extend(ch.to_lowercase());
        } else {
            pending_dash = true;
        }
    }
    out
}

fn is_video_file(p: &Path) -> bool {
    p.is_file() && p.extension().and_then(|e| e.to_str()).map(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

#[cfg(unix)]
fn link_file(src: &Path, dest: &Path) -> std::result::Result<(), String> {
    let abs = std::fs::canonicalize(src).map_err(|e| format!("{}: {e}", src.display()))?;
    std::os::unix::fs::symlink(&abs, dest).map_err(|e| format!("linking {}: {e}", abs.display()))
}

#[cfg(not(unix))]
fn link_file(_src: &Path, _dest: &Path) -> std::result::Result<(), String> {
    Err("links are only supported on Linux and macOS - use copy or move".into())
}

fn place_file(src: &Path, dest: &Path, mode: &str) -> std::result::Result<(), String> {
    match mode {
        "copy" => std::fs::copy(src, dest).map(|_| ()).map_err(|e| format!("copying {}: {e}", src.display())),
        "move" => {
            if std::fs::rename(src, dest).is_ok() {
                return Ok(());
            }
            std::fs::copy(src, dest).map_err(|e| format!("copying {}: {e}", src.display()))?;
            std::fs::remove_file(src).map_err(|e| format!("moving {}: copied, but removing the original failed ({e}) - nothing was changed", src.display()))
        }
        "link" => link_file(src, dest),
        other => Err(format!("unknown placement mode '{other}' (expected link, copy or move)")),
    }
}

/// Does `root` keep writes inside the session's explicit automation write root (or no root set)?
fn inside_write_root(s: &Session, root: &Path) -> bool {
    let Some(guard) = s.automation_write_root.as_ref() else { return true };
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let guard = guard.canonicalize().unwrap_or_else(|_| guard.to_path_buf());
    root == guard || root.starts_with(&guard)
}

/// `review.addEpisode {libraryRoot, title, videoPath, srtPath?, mode?}`: make `<root>/<slug>/`
/// and put the video in it (link by default), plus the optional subtitle (always copied).
pub(crate) fn add_episode(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.addEpisode";
    let root_arg = p.get("libraryRoot").and_then(Value::as_str).ok_or_else(|| bad(CMD, "need libraryRoot"))?;
    let root = PathBuf::from(root_arg);
    if !root.is_dir() {
        return Err(bad(CMD, format!("the library folder {root_arg} does not exist")));
    }
    if !inside_write_root(s, &root) {
        return Err(bad(CMD, format!("write refused: {} is outside the automation write root", root.display())));
    }
    let mode = p.get("mode").and_then(Value::as_str).unwrap_or("link");
    if !matches!(mode, "link" | "copy" | "move") {
        return Err(bad(CMD, format!("unknown placement mode '{mode}' (expected link, copy or move)")));
    }
    let source = p.get("videoPath").and_then(Value::as_str).ok_or_else(|| bad(CMD, "need videoPath"))?;
    let src = PathBuf::from(source);
    if !is_video_file(&src) {
        return Err(bad(CMD, format!("{source} is not a video file (expected one of {VIDEO_EXTS:?})")));
    }
    let srt_src = match p.get("srtPath") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let raw = v.as_str().ok_or_else(|| bad(CMD, "srtPath must be a string"))?.trim();
            if raw.is_empty() {
                None
            } else {
                let path = PathBuf::from(raw);
                if !path.is_file() || !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("srt")) {
                    return Err(bad(CMD, format!("{raw} is not a subtitle file (expected .srt)")));
                }
                Some(path)
            }
        }
    };
    let title = p.get("title").and_then(Value::as_str).unwrap_or("").trim();
    let fallback = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let id = slugify_id(if title.is_empty() { &fallback } else { title });
    if id.is_empty() {
        return Err(bad(CMD, "the episode name needs at least one letter or digit"));
    }
    if SCRATCH_DIRS.contains(&id.as_str()) {
        return Err(bad(CMD, format!("'{id}' is a reserved folder name - pick another")));
    }
    let dir = root.join(&id);
    if dir.exists() {
        return Err(bad(CMD, format!("{} already exists - pick another name", dir.display())));
    }
    let video_name = src.file_name().ok_or_else(|| bad(CMD, format!("{source}: no file name")))?.to_os_string();
    std::fs::create_dir(&dir).map_err(|e| crate::EngineError::Other(format!("{}: {e}", dir.display())))?;
    let dest = dir.join(&video_name);
    let mut srt_dest: Option<PathBuf> = None;
    // Subtitle first, video last: a `move` is the final step, so a failure can never delete the
    // only copy of the video together with the half-made folder (Warnwatch's order).
    let placed = (|| -> std::result::Result<(), String> {
        if let Some(sp) = &srt_src {
            let name = sp.file_name().ok_or("subtitle has no file name")?;
            let d = dir.join(name);
            std::fs::copy(sp, &d).map_err(|e| format!("copying the subtitle: {e}"))?;
            srt_dest = Some(d);
        }
        place_file(&src, &dest, mode)
    })();
    if let Err(e) = placed {
        let _ = std::fs::remove_dir_all(&dir); // ours: it did not exist a moment ago
        return Err(bad(CMD, e));
    }
    Ok(json!({
        "id": id,
        "path": dir.to_string_lossy(),
        "video": dest.to_string_lossy(),
        "srt": srt_dest.map(|d| d.to_string_lossy().into_owned()),
        "mode": mode,
    }))
}

/// Find the folder holding `pipeline.py`: an explicit `pipelineRoot` parameter, else
/// `WARNCRAFT_PIPELINE_ROOT`, else walked up from the cut (its parent is the usual library
/// root), else the caller's `libraryRoot`. A cut need not live beside the pipeline — episodes
/// added under `~/Videos` while the pipeline stays in `~/Documents/test-vision` are the norm.
fn pipeline_root(cut: &Path, p: &Value) -> std::result::Result<PathBuf, String> {
    let mut tried: Vec<PathBuf> = Vec::new();
    let mut consider = |candidate: Option<PathBuf>| -> Option<PathBuf> {
        let dir = candidate?;
        if tried.contains(&dir) {
            return None;
        }
        tried.push(dir.clone());
        dir.join("pipeline.py").is_file().then_some(dir)
    };
    if let Some(found) = consider(p.get("pipelineRoot").and_then(Value::as_str).map(PathBuf::from)) {
        return Ok(found);
    }
    if let Some(env) = std::env::var_os("WARNCRAFT_PIPELINE_ROOT").filter(|v| !v.is_empty())
        && let Some(found) = consider(Some(PathBuf::from(env)))
    {
        return Ok(found);
    }
    let mut dir = cut.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        if let Some(found) = consider(Some(d.clone())) {
            return Ok(found);
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    if let Some(found) = consider(p.get("libraryRoot").and_then(Value::as_str).map(PathBuf::from)) {
        return Ok(found);
    }
    Err(format!(
        "pipeline.py not found (looked in: {}); pass pipelineRoot, set WARNCRAFT_PIPELINE_ROOT, or keep the cut under the pipeline folder",
        tried.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ")
    ))
}

fn venv_python(root: &Path) -> std::result::Result<PathBuf, String> {
    let py = root.join(".venv").join("bin").join("python");
    if !py.is_file() {
        return Err(format!("pipeline venv not found: {}", py.display()));
    }
    Ok(py)
}

fn parse_stages(p: &Value, cmd: &str) -> Result<Vec<String>> {
    let default: Vec<String> = ["asr", "rebuild", "locate", "rebuild", "vision"].iter().map(|s| s.to_string()).collect();
    let Some(raw) = p.get("stages") else { return Ok(default) };
    let list = raw.as_array().ok_or_else(|| bad(cmd, "stages must be a list of stage names"))?;
    let mut out: Vec<String> = Vec::new();
    for v in list {
        let name = v.as_str().unwrap_or("").trim().to_string();
        if !STAGES.contains(&name.as_str()) {
            return Err(bad(cmd, format!("unknown stage '{name}' (expected one of {})", STAGES.join(", "))));
        }
        out.push(name);
    }
    if out.is_empty() {
        return Err(bad(cmd, "no stages given"));
    }
    Ok(out)
}

/// After a successful pipeline run, make the cut playable: encode `review/preview/proxy.mp4`
/// from the cut's own video when it is missing (the pipeline never writes one; S01E04's was
/// made by hand). The proxy matches S01E04's shape: H.264 CRF 18, AAC, sequence-size frame —
/// here the source's own size at square pixels, native frame rate — then peaks via the same
/// ffmpeg fold the Waveform button uses. Progress rides the pipeline job's message; cancel
/// kills the encode like the pipeline child. A proxy failure warns but does not fail the run:
/// the derived data is already written and reviewable, just not seekable.
fn generate_proxy(cut: &Path, job: &PipelineJob, started: Instant) -> Option<String> {
    let preview = cut.join("review").join("preview");
    let proxy = preview.join("proxy.mp4");
    if proxy.is_file() {
        return None;
    }
    let video = afif_library::scan::find_video(cut)?.display_string();
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-y", "-i"]).arg(&video);
    cmd.args([
        "-map",
        "0:v:0",
        "-map",
        "0:a:0?",
        "-vf",
        "scale=trunc(iw/2)*2:trunc(ih/2)*2,setsar=1",
        "-c:v",
        "libx264",
        "-crf",
        "18",
        "-preset",
        "medium",
        "-c:a",
        "aac",
        "-b:a",
        "128k",
        "-movflags",
        "+faststart",
        "-progress",
        "pipe:2",
        "-nostats",
    ]);
    if let Err(e) = std::fs::create_dir_all(&preview) {
        return Some(format!("preview proxy: cannot create {}: {e}", preview.display()));
    }
    cmd.arg(&proxy);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Some(format!("preview proxy: ffmpeg could not start: {e}")),
    };
    let stderr = child.stderr.take();
    let tail = Arc::new(Mutex::new(String::new()));
    let tail2 = Arc::clone(&tail);
    let stderr_handle = std::thread::spawn(move || {
        let Some(stderr) = stderr else { return };
        let mut text = String::new();
        let mut last_pct = 0.0f64;
        for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
            if let Some(us) = line.strip_prefix("out_time_ms=").and_then(|v| v.trim().parse::<f64>().ok()) {
                last_pct = us;
            } else if !line.contains('=') || line.contains(' ') {
                text.push_str(&line);
                text.push('\n');
                if text.len() > 8192 {
                    text.drain(..text.len() - 4096);
                }
            }
        }
        let _ = last_pct;
        *tail2.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = text;
    });
    *job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(child);
    let status = loop {
        {
            let mut slot = job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match slot.as_mut() {
                Some(ch) => match ch.try_wait() {
                    Ok(Some(st)) => break Ok(st),
                    Ok(None) => {}
                    Err(e) => break Err(e),
                },
                None => break Ok(std::process::ExitStatus::default()),
            }
        }
        if job.cancel.load(Ordering::Relaxed) {
            let mut slot = job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(ch) = slot.as_mut() {
                let _ = ch.kill();
            }
            break Ok(std::process::ExitStatus::default());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let _ = stderr_handle.join();
    {
        let mut slot = job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = None;
    }
    if job.cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&proxy);
        return Some("cancelled while making the preview proxy".to_string());
    }
    match status {
        Ok(st) if st.success() && proxy.is_file() => {}
        Ok(st) => {
            let text = tail.lock().unwrap_or_else(std::sync::PoisonError::into_inner).trim().to_string();
            let _ = std::fs::remove_file(&proxy);
            let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
            return Some(format!("preview proxy failed ({}): {last}", st.code().map_or_else(|| "?".to_string(), |c| c.to_string())));
        }
        Err(e) => return Some(format!("preview proxy: waiting for ffmpeg failed: {e}")),
    }
    // Peaks, via the waveform job's own runner on a throwaway job state.
    let _ = started;
    let peaks_state = Arc::new(Mutex::new(Default::default()));
    let peaks_job = crate::review::PeaksJob { state: Arc::clone(&peaks_state), cancel: Arc::clone(&job.cancel) };
    let duration = crate::review::peaks_probe_duration(&proxy).unwrap_or(0.0);
    if duration > 0.0 {
        crate::review::peaks_run(cut.to_path_buf(), duration, peaks_job, Instant::now());
        let state = peaks_state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        if state.ok == Some(false) {
            return Some(format!("preview proxy made, but peaks failed: {}", state.message));
        }
    }
    None
}

fn finish(job: &PipelineJob, started: Instant, ok: Option<bool>, code: Option<i64>, message: String) {
    let mut p = lock(job);
    p.running = false;
    p.ok = ok;
    p.code = code;
    p.elapsed_ms = elapsed_ms(started);
    if ok == Some(true) {
        p.pct = 100.0;
    }
    p.message = message;
    p.finished_unseen = true;
}

struct PipelinePlan {
    root: PathBuf,
    py: PathBuf,
    cut: PathBuf,
    stages: Vec<String>,
    language: Option<String>,
    srt: Option<PathBuf>,
}

fn run_pipeline(plan: PipelinePlan, job: PipelineJob, started: Instant) {
    let PipelinePlan { root, py, cut, stages, language, srt } = plan;
    let mut cmd = Command::new(&py);
    cmd.current_dir(&root).arg(root.join("pipeline.py")).arg("run").arg(&cut).arg("--stages").arg(stages.join(","));
    if let Some(lang) = &language {
        cmd.arg(format!("--language={lang}"));
    }
    if let Some(srt) = &srt {
        cmd.arg(format!("--srt={}", srt.display()));
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return finish(&job, started, Some(false), None, format!("pipeline.py could not start: {e}")),
    };
    let stdout = child.stdout.take();
    // stderr is read to the end on its own thread: a pipeline that dies before speaking the
    // JSON protocol (a lock it cannot create, a bad plan) explains itself only there, and the
    // progress message carries its tail instead of a bare "exited (1)".
    let stderr = child.stderr.take();
    let stderr_tail = Arc::new(Mutex::new(String::new()));
    let stderr_handle = {
        let tail = Arc::clone(&stderr_tail);
        std::thread::spawn(move || {
            let Some(stderr) = stderr else { return };
            let mut text = String::new();
            for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                text.push_str(&line);
                text.push('\n');
                if text.len() > 8192 {
                    text.drain(..text.len() - 4096);
                }
            }
            *tail.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = text;
        })
    };
    *job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(child);
    let reader_state = Arc::clone(&job.state);
    let reader_cancel = Arc::clone(&job.cancel);
    let reader_started = started;
    let reader = std::thread::spawn(move || {
        let Some(stdout) = stdout else { return };
        let mut index = 0usize;
        let mut of = stages.len().max(1) as f64;
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            if reader_cancel.load(Ordering::Relaxed) {
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let event = v.get("event").and_then(Value::as_str).unwrap_or("").to_string();
            let stage = v.get("stage").and_then(Value::as_str).unwrap_or("").to_string();
            let message = v.get("message").and_then(Value::as_str).unwrap_or("").to_string();
            let code = v.get("code").and_then(Value::as_i64);
            if let Some(i) = v.get("index").and_then(Value::as_u64) {
                index = i as usize;
            }
            if let Some(n) = v.get("of").and_then(Value::as_u64) {
                of = n.max(1) as f64;
            }
            let mut p = reader_state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            p.elapsed_ms = elapsed_ms(reader_started);
            match event.as_str() {
                "stage_start" => {
                    p.stage = stage.clone();
                    if !message.is_empty() {
                        p.message = message.clone();
                    }
                    p.pct = ((index.saturating_sub(1)) as f64 / of * 100.0).clamp(0.0, 99.0);
                }
                "stage_done" => {
                    p.stage = stage.clone();
                    if !message.is_empty() {
                        p.message = message.clone();
                    }
                    p.pct = (index as f64 / of * 100.0).clamp(0.0, 100.0);
                }
                "stage_failed" | "error" => {
                    if !stage.is_empty() {
                        p.stage = stage.clone();
                    }
                    if !message.is_empty() {
                        p.message = message.clone();
                    } else if let Some(err) = v.get("error").and_then(Value::as_str) {
                        p.message = err.to_string();
                    }
                }
                "run_end" => {
                    p.code = code.or(p.code);
                    if !message.is_empty() {
                        p.message = message.clone();
                    }
                }
                _ => {}
            }
            let _ = (index, of);
        }
    });
    let status = loop {
        {
            let mut slot = job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match slot.as_mut() {
                Some(ch) => match ch.try_wait() {
                    Ok(Some(st)) => break Ok(st),
                    Ok(None) => {}
                    Err(e) => break Err(e),
                },
                None => break Ok(std::process::ExitStatus::default()),
            }
        }
        if job.cancel.load(Ordering::Relaxed) {
            let mut slot = job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(ch) = slot.as_mut() {
                let _ = ch.kill();
            }
            break Ok(std::process::ExitStatus::default());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let cancelled = job.cancel.load(Ordering::Relaxed);
    let _ = reader.join();
    let _ = stderr_handle.join();
    let stderr_text = stderr_tail.lock().unwrap_or_else(std::sync::PoisonError::into_inner).trim().to_string();
    {
        let mut slot = job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = None;
    }
    let mut p = lock(&job);
    p.elapsed_ms = elapsed_ms(started);
    p.finished_unseen = true;
    if cancelled {
        p.running = false;
        p.ok = None;
        p.code = Some(130);
        p.message = "Pipeline cancelled.".to_string();
        return;
    }
    match status {
        Ok(st) => {
            let code = st.code().map(i64::from);
            let succeeded = st.success() || code == Some(2);
            if succeeded {
                // The pipeline never writes a preview proxy; make one now so the finished cut
                // actually plays and seeks. Non-fatal: the derived data is already complete.
                p.stage = "preview proxy".to_string();
                p.message = "Making the preview proxy…".to_string();
                drop(p);
                if let Some(warning) = generate_proxy(&cut, &job, started) {
                    let mut p = lock(&job);
                    p.message = format!("Pipeline finished, but the preview proxy needs attention: {warning}");
                } else {
                    let mut p = lock(&job);
                    p.message = "Pipeline finished; preview proxy ready.".to_string();
                }
                let mut p = lock(&job);
                p.running = false;
                p.code = code;
                p.ok = Some(true);
                p.elapsed_ms = elapsed_ms(started);
                p.finished_unseen = true;
                p.pct = 100.0;
                return;
            }
            p.running = false;
            p.code = code;
            p.ok = Some(false);
            if p.message.is_empty() || p.message == "Starting…" {
                p.message = if st.success() {
                    "Pipeline finished.".to_string()
                } else if !stderr_text.is_empty() {
                    let tail: Vec<&str> = stderr_text.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
                    let mut tail: Vec<&str> = tail.into_iter().rev().collect();
                    tail.reverse();
                    format!("pipeline.py exited ({}): {}", code.map_or_else(|| "?".to_string(), |c| c.to_string()), tail.join(" | "))
                } else {
                    format!("pipeline.py exited ({})", code.map_or_else(|| "?".to_string(), |c| c.to_string()))
                };
            }
            if p.ok == Some(true) {
                p.pct = 100.0;
            }
        }
        Err(e) => {
            p.running = false;
            p.ok = Some(false);
            p.message = format!("waiting for pipeline.py failed: {e}");
        }
    }
}

/// `review.processCut {cutDir, stages?, language?, srtPath?}`: start the pipeline in the
/// background. One job at a time; a second start while one runs is refused.
pub(crate) fn process_cut(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.processCut";
    let cut_arg = p.get("cutDir").and_then(Value::as_str).ok_or_else(|| bad(CMD, "need cutDir"))?;
    let cut = PathBuf::from(cut_arg);
    if !cut.is_dir() {
        return Err(bad(CMD, format!("cut dir not found: {cut_arg}")));
    }
    if !inside_write_root(s, &cut) {
        return Err(bad(CMD, format!("write refused: {} is outside the automation write root", cut.display())));
    }
    let root = pipeline_root(&cut, p).map_err(|e| bad(CMD, e))?;
    let py = venv_python(&root).map_err(|e| bad(CMD, e))?;
    let stages = parse_stages(p, CMD)?;
    let language = p.get("language").and_then(Value::as_str).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
    let srt = match p.get("srtPath") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let raw = v.as_str().ok_or_else(|| bad(CMD, "srtPath must be a string"))?.trim();
            (!raw.is_empty()).then(|| PathBuf::from(raw))
        }
    };
    if lock(&s.pipeline_job).running {
        return Err(bad(CMD, "a pipeline run is already running"));
    }
    let started = Instant::now();
    {
        let mut state = lock(&s.pipeline_job);
        *state = PipelineProgress {
            running: true,
            cut: cut.to_string_lossy().into_owned(),
            stage: String::new(),
            message: "Starting…".to_string(),
            pct: 0.0,
            elapsed_ms: 0,
            code: None,
            ok: None,
            finished_unseen: false,
        };
    }
    s.pipeline_job.cancel.store(false, Ordering::Relaxed);
    let job = PipelineJob { state: Arc::clone(&s.pipeline_job.state), cancel: Arc::clone(&s.pipeline_job.cancel), child: Arc::clone(&s.pipeline_job.child) };
    let plan = PipelinePlan { root, py, cut, stages, language, srt };
    std::thread::spawn(move || run_pipeline(plan, job, started));
    Ok(json!({"started": true}))
}

pub(crate) fn process_progress(s: &Session) -> Result<Value> {
    let p = lock(&s.pipeline_job).clone();
    Ok(json!({
        "running": p.running,
        "cut": p.cut,
        "stage": p.stage,
        "message": p.message,
        "pct": p.pct,
        "elapsed_ms": p.elapsed_ms,
        "code": p.code,
        "ok": p.ok,
        "finished_unseen": p.finished_unseen,
    }))
}

pub(crate) fn process_cancel(s: &mut Session) -> Result<Value> {
    s.pipeline_job.cancel.store(true, Ordering::Relaxed);
    // Kill immediately so a long stage stops now, not after its next output line.
    let mut slot = s.pipeline_job.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(ch) = slot.as_mut() {
        let _ = ch.kill();
    }
    Ok(json!({"cancelRequested": true}))
}

/// Mark the finished job seen (the Library rescans on it and clears the flag).
pub(crate) fn process_ack(s: &mut Session) -> Result<Value> {
    lock(&s.pipeline_job).finished_unseen = false;
    Ok(json!({"acknowledged": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("warncraft-ingest-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn slugify_id_matches_warnwatch_rules() {
        assert_eq!(slugify_id("The Love Hypothesis (2023)"), "the-love-hypothesis-2023");
        assert_eq!(slugify_id("  FR - Stranger Things - S01E05  "), "fr-stranger-things-s01e05");
        assert_eq!(slugify_id("!!!"), "");
    }

    #[test]
    fn add_episode_links_the_video_and_copies_the_subtitle() {
        let root = scratch("add");
        let source_dir = scratch("src");
        let video = source_dir.join("Episode One.mkv");
        std::fs::write(&video, b"video").unwrap();
        let srt = source_dir.join("subs.srt");
        std::fs::write(&srt, b"1\n00:00:00,000 --> 00:00:01,000\nHello\n").unwrap();
        let mut s = Session::default();
        let out = add_episode(
            &mut s,
            &json!({"libraryRoot": root.to_str().unwrap(), "title": "Episode One!", "videoPath": video.to_str().unwrap(), "srtPath": srt.to_str().unwrap()}),
        )
        .unwrap();
        assert_eq!(out["id"], "episode-one");
        let dir = root.join("episode-one");
        assert!(dir.join("Episode One.mkv").is_file(), "linked video is visible in the cut folder");
        assert!(dir.join("subs.srt").is_file(), "subtitle was copied");
        // A second add with the same title is refused, and nothing is overwritten.
        let again = add_episode(&mut s, &json!({"libraryRoot": root.to_str().unwrap(), "title": "Episode One!", "videoPath": video.to_str().unwrap()}));
        assert!(again.is_err(), "{again:?}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&source_dir);
    }

    #[test]
    fn pipeline_root_is_found_via_library_root_when_the_cut_lives_elsewhere() {
        // The pipeline folder and the cut's parent are different trees (~/Documents/test-vision
        // vs ~/Videos): discovery falls back to the explicit libraryRoot parameter.
        let pipe_root = scratch("pipe");
        std::fs::write(pipe_root.join("pipeline.py"), b"# pipeline\n").unwrap();
        let videos = scratch("videos");
        let cut = videos.join("ep01");
        std::fs::create_dir_all(&cut).unwrap();
        assert_eq!(pipeline_root(&cut, &json!({"libraryRoot": pipe_root.to_str().unwrap()})).unwrap(), pipe_root);
        // An explicit pipelineRoot wins over the library root.
        let other = scratch("pipe2");
        std::fs::write(other.join("pipeline.py"), b"# pipeline\n").unwrap();
        assert_eq!(pipeline_root(&cut, &json!({"libraryRoot": pipe_root.to_str().unwrap(), "pipelineRoot": other.to_str().unwrap()})).unwrap(), other);
        // And a cut directly under the pipeline folder still resolves the old way.
        let beside = pipe_root.join("ep02");
        std::fs::create_dir_all(&beside).unwrap();
        assert_eq!(pipeline_root(&beside, &json!({})).unwrap(), pipe_root);
        // Nothing found names every place that was tried.
        let err = pipeline_root(&cut, &json!({})).unwrap_err();
        assert!(err.contains("pipeline.py not found") && err.contains("WARNCRAFT_PIPELINE_ROOT"), "{err}");
        let _ = std::fs::remove_dir_all(&pipe_root);
        let _ = std::fs::remove_dir_all(&other);
        let _ = std::fs::remove_dir_all(&videos);
    }

    #[test]
    fn generate_proxy_encodes_a_playable_proxy_and_peaks() {
        let Some(ffmpeg) = filmcraft_testkit::ffmpeg_or_skip("proxy generation") else { return };
        let root = scratch("proxy");
        let cut = root.join("cut");
        std::fs::create_dir_all(&cut).unwrap();
        let video = cut.join("episode.mkv");
        let ok = std::process::Command::new(&ffmpeg)
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x180:rate=24:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&video)
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok, "the synthetic source encoded");
        let job = PipelineJob::default();
        let warning = generate_proxy(&cut, &job, Instant::now());
        assert!(warning.is_none(), "proxy generation warns nothing: {warning:?}");
        let proxy = cut.join("review/preview/proxy.mp4");
        assert!(proxy.is_file(), "proxy.mp4 was written");
        assert!(cut.join("review/preview/peaks.json").is_file(), "peaks were generated from it");
        // A second call is a no-op (the proxy already exists).
        assert!(generate_proxy(&cut, &job, Instant::now()).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn add_episode_refuses_reserved_names_and_bad_files() {
        let root = scratch("bad");
        let mut s = Session::default();
        let not_video = root.join("notes.txt");
        std::fs::write(&not_video, b"x").unwrap();
        assert!(add_episode(&mut s, &json!({"libraryRoot": root.to_str().unwrap(), "title": "frames", "videoPath": not_video.to_str().unwrap()})).is_err());
        let video = root.join("e.mkv");
        std::fs::write(&video, b"x").unwrap();
        let err = add_episode(&mut s, &json!({"libraryRoot": root.to_str().unwrap(), "title": "frames", "videoPath": video.to_str().unwrap()}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("reserved"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
