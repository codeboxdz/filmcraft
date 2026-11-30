//! Detect shot boundaries of the cut's preview video with ffmpeg as an external sidecar and write
//! `review/preview/shots.json` (Warnwatch's `warnwatch.shots/1` keys).
//!
//! Same pattern as `peaks`: ffprobe validates the proxy first (a truncated MP4 is refused before any
//! worker starts), ffmpeg runs off the UI thread, progress and cancel live on `Session.shots_job`,
//! the write is atomic, an existing file is untouched on any failure, and nothing outside
//! `<cut>/review/preview/` is written. The scan runs on `review/preview/proxy.mp4`: a cut folder
//! carries no original video here, and the proxy is the picture the reviewer sees.
//!
//! ffmpeg's scene score picks the first frame of each new shot (`select='gt(scene,T)',showinfo`) on
//! a small copy of the picture. Times are then snapped onto the proxy's own frame grid with exact
//! integer maths (`afif_time::Fps`), not floats, so a shot start is a frame start.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard};
use web_time::Instant;

use afif_time::Fps;
use serde_json::{Value, json};

use super::cut_dir;
use super::peaks::{PeaksJob as ShotsJob, PeaksProgress as ShotsProgress, probe, write_atomic};
use crate::commands::bad;
use crate::{Result, Session};

/// The file format key, shared with Warnwatch.
pub const FORMAT: &str = "warnwatch.shots/1";
/// ffmpeg's scene score above which a frame starts a new shot (0..1; 0.3 is the usual start).
const THRESHOLD: f64 = 0.30;
/// Two cuts closer than this are one: a flash or a dissolve fires the score on several frames.
const MIN_GAP_MS: i64 = 250;
/// A "cut" this close to the first frame is not a cut.
const MIN_FROM_START_MS: i64 = 100;
/// More cuts than this (a 2 h film has about 170 000 frames) means the threshold fires on noise.
const MAX_CUTS: usize = 200_000;
/// A shots file larger than this is refused unread.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Times past this (about 115 days) are not video times.
const MAX_TIME_S: f64 = 1.0e7;
const PROXY: &str = "review/preview/proxy.mp4";
const SHOTS: &str = "review/preview/shots.json";
const PROXY_NAME: &str = "proxy.mp4";

fn lock(job: &ShotsJob) -> MutexGuard<'_, ShotsProgress> {
    job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

/// `pts_time:12.345` out of a `showinfo` line, and only out of one.
fn showinfo_time(line: &str) -> Option<f64> {
    if !line.contains("showinfo") {
        return None;
    }
    let rest = line.split("pts_time:").nth(1)?;
    rest.split_whitespace().next()?.parse::<f64>().ok()
}

/// ffprobe's `24000/1001` (or a plain `24`) as an exact rate; `None` for zero or rubbish.
fn parse_rate(text: &str) -> Option<Fps> {
    let (n, d) = text.trim().split_once('/').unwrap_or((text.trim(), "1"));
    Fps::new(n.trim().parse().ok()?, d.trim().parse().ok()?)
}

fn probe_fps(proxy: &Path) -> std::result::Result<Fps, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=r_frame_rate", "-of", "default=noprint_wrappers=1:nokey=1"])
        .arg(proxy)
        .output()
        .map_err(|e| format!("ffprobe could not start: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffprobe failed on the proxy: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    parse_rate(&text).ok_or_else(|| format!("the proxy has no usable video frame rate (ffprobe said {text:?})"))
}

/// Sorted, de-duplicated shot starts in ms: finite times only, snapped onto the frame grid, inside
/// the video, at least `MIN_GAP_MS` apart, none at the very start.
fn normalise(times: &[f64], fps: Fps, duration_ms: i64) -> Vec<i64> {
    let mut ms: Vec<i64> = times.iter().copied().filter(|t| t.is_finite() && *t >= 0.0 && *t <= MAX_TIME_S).map(|t| (t * 1000.0).round() as i64).collect();
    ms.sort_unstable();
    let mut out: Vec<i64> = Vec::new();
    for t in ms {
        let t = fps.frame_to_ms(fps.ms_to_frame(t));
        if t < MIN_FROM_START_MS || (duration_ms > 0 && t >= duration_ms) {
            continue;
        }
        if out.last().is_some_and(|last| t - last < MIN_GAP_MS) {
            continue;
        }
        out.push(t);
    }
    out
}

/// What a shots file holds, after validation.
#[derive(Debug, Clone, PartialEq)]
struct ShotsFile {
    video: String,
    video_bytes: u64,
    duration_s: f64,
    fps: Option<f64>,
    threshold: Option<f64>,
    /// Ascending, unique, not negative.
    cuts_ms: Vec<i64>,
    /// Entries that were not a non-negative whole number of ms.
    skipped: usize,
}

/// Parses and validates a shots file. A hostile entry is skipped and counted; the wrong format or a
/// missing list is an error.
fn parse_file(bytes: &[u8]) -> std::result::Result<ShotsFile, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("shots.json is not valid JSON ({e}); delete it and generate the shots again"))?;
    let format = v.get("format").and_then(Value::as_str).unwrap_or("");
    if format != FORMAT {
        return Err(format!("shots.json has format {format:?}, expected {FORMAT:?}; generate the shots again"));
    }
    let list = v.get("cuts_ms").and_then(Value::as_array).ok_or_else(|| "shots.json has no cuts_ms list; generate the shots again".to_string())?;
    if list.len() > MAX_CUTS {
        return Err(format!("shots.json lists {} cuts (more than {MAX_CUTS}); generate the shots again", list.len()));
    }
    let mut cuts_ms: Vec<i64> = list.iter().filter_map(Value::as_i64).filter(|ms| *ms >= 0).collect();
    let skipped = list.len() - cuts_ms.len();
    cuts_ms.sort_unstable();
    cuts_ms.dedup();
    let finite = |key: &str| v.get(key).and_then(Value::as_f64).filter(|f| f.is_finite() && *f >= 0.0);
    Ok(ShotsFile {
        video: v.get("video").and_then(Value::as_str).unwrap_or("").to_string(),
        video_bytes: v.get("video_bytes").and_then(Value::as_u64).unwrap_or(0),
        duration_s: finite("duration").unwrap_or(0.0),
        fps: finite("fps"),
        threshold: finite("threshold"),
        cuts_ms,
        skipped,
    })
}

/// A scan is stale when it ran on a different file than the proxy now is. With no proxy there is
/// nothing to compare against, so the file is used as it is.
fn is_stale(cut: &Path, file: &ShotsFile) -> bool {
    match std::fs::metadata(cut.join(PROXY)) {
        Ok(m) if m.is_file() => file.video != PROXY_NAME || file.video_bytes != m.len(),
        _ => false,
    }
}

/// `review.shots {cutDir}`: the cut's shot starts. A query; writes nothing. A missing file is not an
/// error (`present: false`); an unreadable or foreign one is, with the way to fix it.
pub(crate) fn query(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.shots";
    let cut = cut_dir(p)?;
    let path = cut.join(SHOTS);
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({"present": false, "stale": false, "cutsMs": [], "note": "review/preview/shots.json is missing; run review.generateShots"}));
        }
        Err(e) => return Err(bad(CMD, format!("cannot read {}: {e}", path.display()))),
    };
    if meta.len() > MAX_FILE_BYTES {
        return Err(bad(CMD, format!("shots.json is {} bytes (more than {MAX_FILE_BYTES}); delete it and generate the shots again", meta.len())));
    }
    let bytes = std::fs::read(&path).map_err(|e| bad(CMD, format!("cannot read {}: {e}", path.display())))?;
    let file = parse_file(&bytes).map_err(|e| bad(CMD, e))?;
    let stale = is_stale(&cut, &file);
    let note = if stale { "the proxy changed since this scan; generate the shots again" } else { "" };
    Ok(json!({
        "present": true,
        "stale": stale,
        "cutsMs": file.cuts_ms,
        "durationMs": (file.duration_s * 1000.0).round() as i64,
        "fps": file.fps,
        "threshold": file.threshold,
        "video": file.video,
        "skipped": file.skipped,
        "note": note,
    }))
}

struct Plan {
    cut: PathBuf,
    proxy: PathBuf,
    duration_s: f64,
    fps: Fps,
}

fn finish(job: &ShotsJob, started: Instant, ok: Option<bool>, message: String) {
    let mut p = lock(job);
    p.running = false;
    p.ok = ok;
    p.elapsed_ms = elapsed_ms(started);
    p.message = message;
    if ok == Some(true) {
        p.pct = 100.0;
    }
}

fn set_progress(job: &ShotsJob, started: Instant, pct: f64) {
    let mut p = lock(job);
    p.pct = pct;
    p.elapsed_ms = elapsed_ms(started);
}

/// What ffmpeg printed on stderr, read to the end so it never blocks on a full pipe.
struct Scan {
    times: Vec<f64>,
    tail: VecDeque<String>,
    too_many: bool,
}

fn read_scan(child: &mut std::process::Child, plan: &Plan, job: &ShotsJob, started: Instant) -> Scan {
    let mut scan = Scan { times: Vec::new(), tail: VecDeque::new(), too_many: false };
    let Some(stderr) = child.stderr.take() else { return scan };
    let mut reader = BufReader::new(stderr);
    let mut buf = Vec::new();
    loop {
        if job.cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            break;
        }
        buf.clear();
        // Bounded: ffmpeg lines are short; a longer one is split rather than buffered whole.
        match reader.by_ref().take(65_536).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&buf);
        let line = text.trim_end();
        if let Some(t) = showinfo_time(line) {
            if scan.times.len() >= MAX_CUTS {
                scan.too_many = true;
                let _ = child.kill();
                break;
            }
            scan.times.push(t);
        } else if let Some(us) = line.strip_prefix("out_time_ms=").and_then(|v| v.trim().parse::<f64>().ok()) {
            set_progress(job, started, (us / (plan.duration_s * 1_000_000.0) * 100.0).clamp(0.0, 99.9));
        } else if !(line.contains('=') && !line.contains(' ')) && !line.is_empty() {
            // Anything that is not a `-progress` key=value line is kept for the error message.
            scan.tail.push_back(line.to_string());
            if scan.tail.len() > 40 {
                scan.tail.pop_front();
            }
        }
    }
    scan
}

fn run(plan: Plan, job: ShotsJob, started: Instant) {
    let filter = format!("scale=320:-2:flags=fast_bilinear,select='gt(scene,{THRESHOLD})',showinfo");
    let spawned = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-nostats", "-progress", "pipe:2", "-threads", "4", "-i"])
        .arg(&plan.proxy)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", filter.as_str(), "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return finish(&job, started, Some(false), format!("ffmpeg could not start: {e}")),
    };
    let scan = read_scan(&mut child, &plan, &job, started);
    let status = child.wait();
    if job.cancel.load(Ordering::Relaxed) {
        return finish(&job, started, None, "Shot detection cancelled; shots.json was left unchanged.".to_string());
    }
    if scan.too_many {
        return finish(
            &job,
            started,
            Some(false),
            format!("the scan found more than {MAX_CUTS} cuts, so the threshold is firing on noise; shots.json was left unchanged"),
        );
    }
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            let log: Vec<String> = scan.tail.into_iter().collect();
            return finish(&job, started, Some(false), format!("ffmpeg failed ({s}):\n{}", log.join("\n")));
        }
        Err(e) => return finish(&job, started, Some(false), format!("ffmpeg wait failed: {e}")),
    }
    let duration_ms = (plan.duration_s * 1000.0).round() as i64;
    let cuts = normalise(&scan.times, plan.fps, duration_ms);
    let bytes = std::fs::metadata(&plan.proxy).map_or(0, |m| m.len());
    let body = json!({
        "format": FORMAT,
        "video": PROXY_NAME,
        "video_bytes": bytes,
        "duration": plan.duration_s,
        "fps": f64::from(plan.fps.num()) / f64::from(plan.fps.den()),
        "threshold": THRESHOLD,
        "cuts_ms": cuts,
    })
    .to_string()
    .into_bytes();
    match write_atomic(&plan.cut.join(SHOTS), &body) {
        Ok(()) => finish(&job, started, Some(true), format!("Found {} shot boundaries in {} ms.", cuts.len(), elapsed_ms(started))),
        Err(e) => finish(&job, started, Some(false), e),
    }
}

/// Start detection. ffprobe validates the proxy (duration and a usable frame rate) first; on any
/// failure no worker starts and an existing shots.json is untouched.
pub fn generate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.generateShots";
    let cut = super::write_dir(s, p)?;
    let proxy = cut.join(PROXY);
    if !proxy.is_file() {
        return Err(bad(CMD, "review/preview/proxy.mp4 is missing; generate a proxy first"));
    }
    let duration_s = probe(&proxy, false).map_err(|e| bad(CMD, e))?;
    let fps = probe_fps(&proxy).map_err(|e| bad(CMD, e))?;
    if lock(&s.shots_job).running {
        return Err(bad(CMD, "a shot detection is already running"));
    }
    let started = Instant::now();
    *lock(&s.shots_job) = ShotsProgress { running: true, cut: cut.to_string_lossy().into_owned(), phase: "scanning".to_string(), ..ShotsProgress::default() };
    s.shots_job.cancel.store(false, Ordering::Relaxed);
    let job = ShotsJob { state: Arc::clone(&s.shots_job.state), cancel: Arc::clone(&s.shots_job.cancel) };
    let plan = Plan { cut, proxy, duration_s, fps };
    std::thread::spawn(move || run(plan, job, started));
    Ok(json!({"started": true, "durationS": duration_s}))
}

/// `review.shotsProgress`: the running job, or the last result.
pub fn progress(s: &Session) -> Value {
    let p = lock(&s.shots_job).clone();
    json!({
        "running": p.running, "cut": p.cut, "phase": p.phase, "pct": p.pct,
        "elapsed_ms": p.elapsed_ms, "message": p.message, "ok": p.ok,
    })
}

/// `review.cancelShots`: ask the worker to stop. It kills ffmpeg and leaves shots.json untouched.
pub fn cancel(s: &Session) -> Value {
    s.shots_job.cancel.store(true, Ordering::Relaxed);
    json!({"cancelRequested": true})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fps() -> Fps {
        Fps::new(24_000, 1_001).unwrap_or(Fps::FPS_24)
    }

    fn file_json(video: &str, bytes: u64, cuts: &Value) -> Vec<u8> {
        json!({"format": FORMAT, "video": video, "video_bytes": bytes, "duration": 60.0, "fps": 23.976, "threshold": 0.3, "cuts_ms": cuts})
            .to_string()
            .into_bytes()
    }

    #[test]
    fn showinfo_time_reads_only_showinfo_lines() {
        let line = "[Parsed_showinfo_2 @ 0x55d] n:   3 pts:  8008 pts_time:8.008 duration: 1001 fmt:yuv420p";
        assert_eq!(showinfo_time(line), Some(8.008));
        assert_eq!(showinfo_time("frame=1 pts_time:9.0"), None);
        assert_eq!(showinfo_time("[Parsed_showinfo_2 @ 0x1] no time here"), None);
    }

    #[test]
    fn rates_are_exact_rationals_and_rubbish_is_refused() {
        assert_eq!(parse_rate("24000/1001\n"), Fps::new(24_000, 1_001));
        assert_eq!(parse_rate("25"), Fps::new(25, 1));
        for text in ["", "0/0", "24/0", "abc", "-1/1", "1/x"] {
            assert_eq!(parse_rate(text), None, "{text:?}");
        }
    }

    #[test]
    fn cuts_are_ordered_on_the_grid_apart_and_inside_the_video() {
        let out = normalise(&[12.0, 5.0, 0.02, 5.1, 99.0, f64::NAN, -3.0, f64::INFINITY, 1.0e12], fps(), 60_000);
        assert!(!out.is_empty() && out.len() <= 2, "{out:?}");
        for pair in out.windows(2) {
            assert!(pair[1] - pair[0] >= MIN_GAP_MS, "{out:?}");
        }
        for ms in &out {
            assert_eq!(fps().snap_ms(*ms), *ms, "a cut must sit on a frame start: {out:?}");
            assert!((MIN_FROM_START_MS..60_000).contains(ms), "{out:?}");
        }
        assert!(normalise(&[], fps(), 60_000).is_empty());
    }

    #[test]
    fn a_flash_of_close_cuts_is_one_shot_start() {
        let out = normalise(&[5.000, 5.041, 5.083, 5.2], fps(), 60_000);
        assert_eq!(out.len(), 1, "{out:?}");
    }

    #[test]
    fn a_hostile_file_is_skipped_entry_by_entry_or_refused() {
        let file = parse_file(&file_json("proxy.mp4", 9, &json!([5000, 1000, 1000, -4, 2.5, "x", null, 2000]))).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(file.cuts_ms, [1000, 2000, 5000]);
        assert_eq!(file.skipped, 4);
        for bytes in [&b"not json"[..], b"[]", b"{\"format\":\"warnwatch.shots/0\",\"cuts_ms\":[]}", b"{\"format\":\"warnwatch.shots/1\"}"] {
            let err = parse_file(bytes).unwrap_err();
            assert!(err.contains("shots.json"), "{err}");
        }
        let many = json!(vec![1; MAX_CUTS + 1]);
        assert!(parse_file(&file_json("proxy.mp4", 1, &many)).is_err());
    }

    #[test]
    fn the_query_reports_missing_stale_and_unreadable_files() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let cut = dir.path();
        std::fs::create_dir_all(cut.join("review/preview")).unwrap_or_else(|e| panic!("{e}"));
        let params = json!({"cutDir": cut.to_str().unwrap_or_default()});
        let mut s = Session::default();

        let none = query(&mut s, &params).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((none["present"].clone(), none["cutsMs"].clone()), (json!(false), json!([])));

        std::fs::write(cut.join(PROXY), b"0123456789").unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(cut.join(SHOTS), file_json("proxy.mp4", 10, &json!([3000, 1000]))).unwrap_or_else(|e| panic!("{e}"));
        let fresh = query(&mut s, &params).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((fresh["present"].clone(), fresh["stale"].clone(), fresh["cutsMs"].clone()), (json!(true), json!(false), json!([1000, 3000])));

        std::fs::write(cut.join(PROXY), b"a different, longer file").unwrap_or_else(|e| panic!("{e}"));
        let stale = query(&mut s, &params).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(stale["stale"], json!(true), "a changed proxy makes the scan stale");

        std::fs::write(cut.join(SHOTS), b"{\"format\":\"warnwatch.shots/1\",").unwrap_or_else(|e| panic!("{e}"));
        let err = query(&mut s, &params).unwrap_err().to_string();
        assert!(err.contains("generate the shots again"), "{err}");
    }

    #[test]
    fn a_missing_or_truncated_proxy_is_refused_without_touching_shots() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let cut = dir.path();
        std::fs::create_dir_all(cut.join("review/preview")).unwrap_or_else(|e| panic!("{e}"));
        let kept = file_json("proxy.mp4", 1, &json!([1000]));
        std::fs::write(cut.join(SHOTS), &kept).unwrap_or_else(|e| panic!("{e}"));
        let params = json!({"cutDir": cut.to_str().unwrap_or_default()});
        let mut s = Session::default();

        let err = generate(&mut s, &params).unwrap_err().to_string();
        assert!(err.contains("proxy.mp4 is missing"), "{err}");

        std::fs::write(cut.join(PROXY), b"not an mp4").unwrap_or_else(|e| panic!("{e}"));
        let err = generate(&mut s, &params).unwrap_err().to_string();
        assert!(err.contains("ffprobe") || err.contains("truncated") || err.contains("duration"), "{err}");

        assert_eq!(std::fs::read(cut.join(SHOTS)).unwrap_or_default(), kept, "a refused run leaves shots.json untouched");
        assert!(!lock(&s.shots_job).running);
    }
}
