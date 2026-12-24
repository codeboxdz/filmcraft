//! Generate `review/preview/peaks.json` from the cut's proxy with ffmpeg as an external sidecar.
//!
//! ffmpeg decodes to f32le mono 8 kHz on stdout. We fold that stream into 100 ms bins as it
//! arrives, so memory use is bounded by the number of bins, not by the length of the audio.
//! ffprobe supplies the real duration: there is no silent 60 s fallback.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use web_time::Instant;

use serde_json::{Value, json};

use crate::{Result, Session};

const RATE: usize = 8_000;
const BIN_SAMPLES: usize = RATE / 10; // 100 ms

#[derive(Clone, Debug, Default)]
pub struct PeaksProgress {
    pub running: bool,
    pub cut: String,
    pub phase: String,
    pub pct: f64,
    pub elapsed_ms: i64,
    pub message: String,
    pub ok: Option<bool>,
}

#[derive(Default)]
pub struct PeaksJob {
    pub state: Arc<Mutex<PeaksProgress>>,
    pub cancel: Arc<AtomicBool>,
}

pub(super) fn probe(proxy: &Path, audio: bool) -> std::result::Result<f64, String> {
    let mut cmd = Command::new("ffprobe");
    cmd.args(["-v", "error"]);
    if audio {
        cmd.args(["-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"]);
    } else {
        cmd.args(["-show_entries", "format=duration", "-of", "default=noprint_wrappers=1:nokey=1"]);
    }
    cmd.arg(proxy);
    let out = cmd.output().map_err(|e| format!("ffprobe could not start: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffprobe failed on the proxy: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if audio {
        return if text.contains("audio") { Ok(0.0) } else { Err("the proxy has no audio stream".to_string()) };
    }
    let duration: f64 = text.parse().map_err(|_| "ffprobe did not report a usable proxy duration (a truncated MP4 has no moov)".to_string())?;
    if !duration.is_finite() || duration <= 1.0 {
        return Err(format!("the proxy duration {duration:?} is not usable; it may be truncated"));
    }
    Ok(duration)
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> std::result::Result<(), String> {
    let parent = path.parent().ok_or_else(|| "path has no parent directory".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let name = path.file_name().map_or_else(|| "file".to_string(), |n| n.to_string_lossy().into_owned());
    let tmp = parent.join(format!(".{name}.tmp-{}-{nanos}", std::process::id()));
    {
        let mut file = std::fs::File::create(&tmp).map_err(|e| format!("cannot create the temp file for {}: {e}", path.display()))?;
        file.write_all(bytes).map_err(|e| format!("cannot write the temp file for {}: {e}", path.display()))?;
        file.sync_all().map_err(|e| format!("cannot fsync the temp file for {}: {e}", path.display()))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot rename the temp file to {}: {e}", path.display())
    })
}

fn run(cut: PathBuf, duration: f64, job: PeaksJob, started: Instant) {
    let proxy = cut.join("review/preview/proxy.mp4");
    let peaks_path = cut.join("review/preview/peaks.json");
    let bins = (duration * 10.0).ceil().max(1.0) as usize;
    let bins = bins.min(10_000_000);
    let mut peaks = vec![0.0_f32; bins];
    let mut child = match Command::new("ffmpeg")
        .args(["-nostdin", "-y", "-i"])
        .arg(&proxy)
        .args(["-vn", "-map", "0:a:0", "-c:a", "pcm_f32le", "-ar", "8000", "-ac", "1", "-f", "f32le", "-nostats", "-progress", "pipe:2", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let mut p = job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            p.running = false;
            p.message = format!("ffmpeg could not start: {e}");
            return;
        }
    };

    // Progress on stderr is read on its own thread so the binary stdout never blocks on a full
    // pipe. `out_time_ms=` is actually microseconds.
    let stderr = child.stderr.take();
    let progress_state = Arc::clone(&job.state);
    let progress_cancel = Arc::clone(&job.cancel);
    let progress_started = started;
    let stderr_handle = std::thread::spawn(move || {
        let Some(stderr) = stderr else { return };
        for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
            if progress_cancel.load(Ordering::Relaxed) {
                break;
            }
            if let Some(us) = line.strip_prefix("out_time_ms=").and_then(|v| v.trim().parse::<f64>().ok()) {
                let pct = (us / (duration * 1_000_000.0) * 100.0).clamp(0.0, 99.9);
                if let Ok(mut p) = progress_state.lock() {
                    p.pct = pct;
                    p.elapsed_ms = progress_started.elapsed().as_millis() as i64;
                }
            }
        }
    });

    let mut stdout = child.stdout.take();
    let mut buf = [0_u8; 8_000]; // 1000 floats: no whole-file buffering
    let mut carry: Vec<u8> = Vec::with_capacity(4);
    let mut samples = 0_usize;
    let mut failed = None;
    'read: loop {
        if job.cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            break 'read;
        }
        let Some(stream) = stdout.as_mut() else { break 'read };
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                failed = Some(format!("reading ffmpeg audio failed: {e}"));
                break 'read;
            }
        };
        carry.extend_from_slice(&buf[..n]);
        let whole = carry.len() / 4 * 4;
        for chunk in carry[..whole].as_chunks::<4>().0 {
            let value = f32::from_le_bytes(*chunk);
            let bin = samples / BIN_SAMPLES;
            if bin < bins {
                let a = value.abs();
                if a > peaks[bin] {
                    peaks[bin] = a;
                }
            }
            samples += 1;
        }
        carry.drain(..whole);
    }
    let _ = stderr_handle.join();
    let status_failed = match child.wait() {
        Ok(status) => !status.success(),
        Err(e) => {
            failed = Some(format!("ffmpeg wait failed: {e}"));
            true
        }
    };
    let cancelled = job.cancel.load(Ordering::Relaxed);
    let mut p = job.state.lock().unwrap_or_else(|e| e.into_inner());
    p.elapsed_ms = started.elapsed().as_millis() as i64;
    p.running = false;
    if cancelled {
        p.message = "Waveform generation cancelled; peaks.json was left unchanged.".to_string();
        return;
    }
    if status_failed || failed.is_some() {
        p.ok = Some(false);
        p.message = failed.unwrap_or_else(|| "ffmpeg failed while decoding the proxy".to_string());
        return;
    }
    if samples == 0 {
        p.ok = Some(false);
        p.message = "the proxy has an audio stream but it decoded to zero samples".to_string();
        return;
    }
    let rounded: Vec<f64> = peaks.iter().map(|v| ((*v * 10_000.0).round() / 10_000.0) as f64).collect();
    let bytes = json!({"duration": duration, "samples": bins, "peaks": rounded}).to_string().into_bytes();
    match write_atomic(&peaks_path, &bytes) {
        Ok(()) => {
            p.ok = Some(true);
            p.pct = 100.0;
            p.message = format!("Wrote {bins} bins from {samples} samples in {} ms.", p.elapsed_ms);
        }
        Err(e) => {
            p.ok = Some(false);
            p.message = e;
        }
    }
}

/// Start generation. ffprobe validates the proxy and its audio stream first; on any failure no
/// worker starts and an existing peaks.json is untouched.
pub fn generate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.generatePeaks";
    let cut = super::write_dir(s, p)?;
    let cut_arg = cut.to_string_lossy().to_string();
    let proxy = cut.join("review/preview/proxy.mp4");
    if !proxy.is_file() {
        return Err(crate::commands::bad(CMD, "review/preview/proxy.mp4 is missing; generate a proxy first"));
    }
    let duration = probe(&proxy, false).map_err(|e| crate::commands::bad(CMD, e))?;
    probe(&proxy, true).map_err(|e| crate::commands::bad(CMD, e))?;
    if s.peaks_job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).running {
        return Err(crate::commands::bad(CMD, "a waveform generation is already running"));
    }
    let started = Instant::now();
    {
        let mut state = s.peaks_job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *state = PeaksProgress { running: true, cut: cut_arg.to_string(), phase: "decoding".to_string(), message: String::new(), ..PeaksProgress::default() };
    }
    s.peaks_job.cancel.store(false, Ordering::Relaxed);
    let job = PeaksJob { state: Arc::clone(&s.peaks_job.state), cancel: Arc::clone(&s.peaks_job.cancel) };
    std::thread::spawn(move || run(cut, duration, job, started));
    Ok(json!({"started": true, "bins": (duration * 10.0).ceil().max(1.0) as usize}))
}

/// The proxy's duration in seconds, for a caller finishing a cut's preview set (ingest).
pub(crate) fn peaks_probe_duration(proxy: &Path) -> std::result::Result<f64, String> {
    probe(proxy, false)
}

/// Run the peaks fold synchronously on a caller-owned job state (ingest's proxy step).
pub(crate) fn peaks_run(cut: PathBuf, duration: f64, job: PeaksJob, started: Instant) {
    run(cut, duration, job, started)
}

pub fn progress(s: &Session) -> Value {
    let p = s.peaks_job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    json!({
        "running": p.running, "cut": p.cut, "phase": p.phase, "pct": p.pct,
        "elapsed_ms": p.elapsed_ms, "message": p.message, "ok": p.ok,
    })
}

pub fn cancel(s: &Session) -> Value {
    s.peaks_job.cancel.store(true, Ordering::Relaxed);
    json!({"cancelRequested": true})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let cut = std::env::temp_dir().join(format!("warncraft-peaks-{nanos}"));
        std::fs::create_dir_all(cut.join("review/preview")).unwrap();
        cut
    }

    #[test]
    fn a_missing_or_truncated_proxy_is_refused_without_touching_peaks() {
        let cut = scratch();
        let peaks = cut.join("review/preview/peaks.json");
        std::fs::write(&peaks, b"{\"kept\":true}").unwrap();
        let params = json!({"cutDir": cut.to_str().unwrap()});
        let mut session = Session::default();

        let err = generate(&mut session, &params).unwrap_err().to_string();
        assert!(err.contains("proxy.mp4 is missing"), "{err}");
        assert_eq!(std::fs::read(&peaks).unwrap(), b"{\"kept\":true}");

        std::fs::write(cut.join("review/preview/proxy.mp4"), b"not an mp4").unwrap();
        let err = generate(&mut session, &params).unwrap_err().to_string();
        assert!(err.contains("ffprobe") || err.contains("truncated") || err.contains("duration"), "{err}");
        assert_eq!(std::fs::read(&peaks).unwrap(), b"{\"kept\":true}", "a failed run leaves peaks.json untouched");
        assert!(!session.peaks_job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).running);
        let _ = std::fs::remove_dir_all(&cut);
    }
}
