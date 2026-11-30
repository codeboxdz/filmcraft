//! Real-data check of `review.generateShots`. The excerpt is a 30 s re-encode of the S01E04 proxy
//! held at `plan/click-check/shot-excerpt` (untracked scratch). Point `WARNCRAFT_SHOT_EXCERPT` at a
//! copy of that cut folder; the test skips with a clear message when the variable is unset or
//! ffmpeg is not installed.

use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use afif_time::Fps;
use filmcraft_engine::Session;
use serde_json::{Value, json};

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok()
}

fn direct_count(proxy: &PathBuf) -> usize {
    let filter = "scale=320:-2:flags=fast_bilinear,select='gt(scene,0.30)',showinfo";
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-nostats", "-progress", "pipe:2", "-threads", "4", "-i"])
        .arg(proxy)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", filter, "-f", "null", "-"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("ffmpeg run");
    assert!(out.status.success(), "direct ffmpeg scan failed");
    let text = String::from_utf8_lossy(&out.stderr);
    text.lines()
        .filter(|line| line.contains("showinfo"))
        .filter_map(|line| line.split_whitespace().find_map(|w| w.strip_prefix("pts_time:")).and_then(|v| v.parse::<f64>().ok()))
        .count()
}

#[test]
fn shots_generator_runs_on_the_real_excerpt() {
    let Some(src) = std::env::var_os("WARNCRAFT_SHOT_EXCERPT") else {
        eprintln!("SKIP: WARNCRAFT_SHOT_EXCERPT is not set (see plan/click-check/shot-excerpt)");
        return;
    };
    if !ffmpeg_available() {
        eprintln!("SKIP: ffmpeg is not installed");
        return;
    }
    let src = PathBuf::from(src);
    let nanos = Instant::now().elapsed().as_nanos();
    let temp = std::env::temp_dir().join(format!("warncraft-shots-excerpt-{nanos}"));
    let preview = temp.join("review/preview");
    std::fs::create_dir_all(&preview).expect("temp cut dir");
    let proxy = preview.join("proxy.mp4");
    std::fs::copy(src.join("review/preview/proxy.mp4"), &proxy).expect("copy proxy");
    let shots_path = preview.join("shots.json");
    let _ = std::fs::remove_file(&shots_path);

    let mut session = Session::default();
    let cut = temp.to_string_lossy().to_string();
    let started = session.execute("review.generateShots", json!({"cutDir": cut})).expect("start");
    assert_eq!(started["started"], true);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut progress: Value = json!({"running": true});
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
        progress = session.execute("review.shotsProgress", json!({})).expect("progress");
        if progress["running"] != true {
            break;
        }
    }
    assert_ne!(progress["running"], true, "the scan did not finish");
    assert_eq!(progress["ok"].as_bool(), Some(true), "scan failed: {}", progress["message"]);

    let file: Value = serde_json::from_slice(&std::fs::read(&shots_path).expect("shots.json")).expect("parse shots.json");
    let cuts: Vec<i64> = file["cuts_ms"].as_array().expect("cuts_ms").iter().filter_map(Value::as_i64).collect();
    assert!(cuts.len() >= 2, "the excerpt must contain at least two starts");
    assert!(cuts.windows(2).all(|w| w[0] < w[1]), "starts must ascend without duplicates");
    let fps = Fps::new(24_000, 1_001).expect("24000/1001");
    assert!(cuts.iter().all(|ms| fps.frame_to_ms(fps.ms_to_frame(*ms)) == *ms), "every start must sit on the proxy frame grid");
    assert_eq!(cuts.len(), direct_count(&proxy), "generator count must equal the direct ffmpeg count");
    let _ = std::fs::remove_dir_all(&temp);
}
