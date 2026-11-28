//! One cut in full: the gated machine layers, the quality report, the preview files, the waveform and
//! the stage records. Everything behind the manifest gate ([`crate::gate`]); a cut that fails the gate
//! still loads, with its problems and no machine data.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::events::{EventsLayer, parse_events};
use crate::gate::{Verified, verify};
use crate::hits::{HitsLayer, parse_hits};
use crate::scan::{CutSummary, DerivedState, summarize};
use crate::status::{StageRecord, read_status};
use crate::util::{CutPath, MAX_FILE_BYTES, clip, count_of, read_bounded, secs_to_ms, str_list, str_of};
use afif_time::Ms;

/// A waveform with more samples than this is refused (100 per second over 11 hours).
const MAX_PEAKS: usize = 4_000_000;

/// The quality report (`quality.json`): library-card material. No text in it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QualityInfo {
    pub lang: Option<String>,
    pub runs: Vec<String>,
    pub events: Option<u32>,
    pub groups: Option<u32>,
    pub status_counts: BTreeMap<String, u32>,
    pub review_queue: BTreeMap<String, u32>,
    /// `subtitle` when recall and precision were measured against one, `none` otherwise.
    pub ground_truth: Option<String>,
    pub note: Option<String>,
}

/// The waveform from `review/preview/peaks.json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Peaks {
    pub duration_ms: Option<Ms>,
    /// Peak per bin, finite and not negative (values above 1.0 occur and are kept).
    pub values: Vec<f32>,
}

/// Which preview files exist. Whether the proxy plays (a truncated encode has no `moov` atom) is for
/// `afif-media` to say; this crate never runs ffprobe.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreviewFiles {
    pub proxy: Option<CutPath>,
    pub peaks: Option<CutPath>,
    pub sprite: Option<CutPath>,
}

/// Everything known about one cut.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CutDetail {
    pub summary: CutSummary,
    pub hits: Option<HitsLayer>,
    /// The visual (SigLIP) hit groups; `None` when the vision stage has not run or its manifest fails.
    pub visual_hits: Option<HitsLayer>,
    pub events: Option<EventsLayer>,
    pub quality: Option<QualityInfo>,
    pub preview: PreviewFiles,
    pub peaks: Option<Peaks>,
    pub stages: Vec<StageRecord>,
    /// Every reason something is missing, as sentences.
    pub problems: Vec<String>,
}

/// The gated read of `audio/derived/`.
pub(crate) struct Derived {
    pub state: DerivedState,
    pub lang: Option<String>,
    pub hits: Option<HitsLayer>,
    pub events: Option<EventsLayer>,
    pub quality: Option<QualityInfo>,
}

impl Derived {
    fn without_data(state: DerivedState) -> Self {
        Self { state, lang: None, hits: None, events: None, quality: None }
    }
}

fn counts(o: &Map<String, Value>, key: &str) -> BTreeMap<String, u32> {
    o.get(key)
        .and_then(Value::as_object)
        .map(|m| m.iter().take(64).filter_map(|(k, v)| v.as_u64().map(|n| (clip(k), u32::try_from(n).unwrap_or(u32::MAX)))).collect())
        .unwrap_or_default()
}

fn parse_quality(bytes: &[u8]) -> Result<QualityInfo, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("quality unreadable ({e})"))?;
    let o = v.as_object().ok_or_else(|| "quality file is not a JSON object".to_string())?;
    Ok(QualityInfo {
        lang: str_of(o, "lang"),
        runs: str_list(o, "runs"),
        events: count_of(o, "events"),
        groups: count_of(o, "groups"),
        status_counts: counts(o, "status_counts"),
        review_queue: counts(o, "review_queue"),
        ground_truth: str_of(o, "ground_truth"),
        note: str_of(o, "note"),
    })
}

/// Parses one listed file, recording why it is missing or unreadable.
fn layer<T>(v: &Verified, name: &str, required: bool, parse: fn(&[u8]) -> Result<T, String>, problems: &mut Vec<String>) -> Option<T> {
    let Some(bytes) = v.bytes(name) else {
        if required {
            problems.push(format!("{name} is not listed in the manifest"));
        }
        return None;
    };
    parse(bytes).map_err(|e| problems.push(format!("{name}: {e}"))).ok()
}

/// Reads `audio/derived/` behind the manifest gate. Never fails; the state says what happened.
pub(crate) fn read_derived(cut: &Path) -> (Derived, Vec<String>) {
    let dir = cut.join("audio/derived");
    let manifest = dir.join("manifest.json");
    if !manifest.exists() && !dir.join("hits.json").exists() {
        return (Derived::without_data(DerivedState::Absent), Vec::new());
    }
    let verified = match verify(&manifest) {
        Ok(v) => v,
        Err(e) => {
            let problems = e.problems();
            return (Derived::without_data(DerivedState::Incomplete(problems.clone())), problems);
        }
    };
    let mut problems = Vec::new();
    let hits = layer(&verified, "hits.json", true, parse_hits, &mut problems);
    let events = layer(&verified, "language_events.json", true, parse_events, &mut problems);
    let quality = layer(&verified, "quality.json", false, parse_quality, &mut problems);
    let lang = hits.as_ref().and_then(|h| h.lang.clone()).or_else(|| verified.lang().map(str::to_string));
    let state = if problems.is_empty() { DerivedState::Verified } else { DerivedState::Incomplete(problems.clone()) };
    (Derived { state, lang, hits, events, quality }, problems)
}

/// The visual branch has its own manifest. Nothing on disk is not a problem; a manifest that does not
/// verify is, and the groups are then not shown.
fn read_visual(cut: &Path) -> (Option<HitsLayer>, Vec<String>) {
    let dir = cut.join("audio/derived");
    let manifest = dir.join("visual_hits.manifest.json");
    if !manifest.exists() && !dir.join("visual_hits.json").exists() {
        return (None, Vec::new());
    }
    let mut problems = Vec::new();
    match verify(&manifest) {
        Err(e) => problems.extend(e.problems().into_iter().map(|p| format!("visual hits: {p}"))),
        Ok(v) => return (layer(&v, "visual_hits.json", true, parse_hits, &mut problems), problems),
    }
    (None, problems)
}

fn read_peaks(path: &Path) -> Result<Peaks, String> {
    let bytes = read_bounded(path, MAX_FILE_BYTES)?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("peaks.json unreadable ({e})"))?;
    let list = v.get("peaks").and_then(Value::as_array).ok_or_else(|| "peaks.json has no peaks list".to_string())?;
    if list.len() > MAX_PEAKS {
        return Err(format!("peaks.json has {} samples (more than {MAX_PEAKS})", list.len()));
    }
    // An unusable sample becomes 0 so every later bin keeps its place on the timeline; a huge one is capped.
    let values = list.iter().map(|p| p.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map_or(0.0, |f| f.min(1.0e6) as f32)).collect();
    Ok(Peaks { duration_ms: v.get("duration").and_then(Value::as_f64).and_then(secs_to_ms), values })
}

fn existing(p: std::path::PathBuf) -> Option<CutPath> {
    p.is_file().then(|| CutPath::new(p))
}

/// Loads everything about one cut folder. Never fails: a cut whose derived set does not verify, a
/// corrupt status file or a missing preview are each reported in [`CutDetail::problems`].
#[must_use]
pub fn load_cut_detail(cut: &Path) -> CutDetail {
    let (derived, mut problems) = read_derived(cut);
    let summary = summarize(cut, &derived);
    if let Some(why) = &summary.video_problem {
        problems.push(why.clone());
    }
    let (visual_hits, visual_problems) = read_visual(cut);
    problems.extend(visual_problems);
    let stages = read_status(cut).unwrap_or_else(|e| {
        problems.push(e);
        Vec::new()
    });
    let preview_dir = cut.join("review/preview");
    let preview = PreviewFiles {
        proxy: existing(preview_dir.join("proxy.mp4")),
        peaks: existing(preview_dir.join("peaks.json")),
        sprite: existing(preview_dir.join("thumb-sprite.jpg")),
    };
    let peaks = preview.peaks.as_ref().and_then(|p| read_peaks(p.as_path()).map_err(|e| problems.push(e)).ok());
    CutDetail { summary, hits: derived.hits, visual_hits, events: derived.events, quality: derived.quality, preview, peaks, stages, problems }
}

#[cfg(test)]
mod tests {
    use super::{load_cut_detail, parse_quality};
    use crate::scan::DerivedState;
    use crate::testutil::{TempDir, fixture, write, write_with_manifest};

    // Quality report copied from a real cut's quality.json (FR S01E04): no subtitle, so no recall.
    const QUALITY: &str = r#"{"lang":"fr","wordlist":"seed-from-dialogue_branch.py:daa4851b45","runs":["large-v3"],"events":2,"groups":3,
        "status_counts":{"review":3},"review_queue":{"yes":3,"locate":0,"low":0},"found_by_counts":{"1":3},"per_run_hits":{"large-v3":4},
        "subtitle":null,"ground_truth":"none","note":"no primary subtitle for this cut"}"#;

    #[test]
    fn the_real_quality_report_parses() {
        let q = parse_quality(QUALITY.as_bytes()).expect("parses");
        assert_eq!((q.events, q.groups), (Some(2), Some(3)));
        assert_eq!(q.review_queue.get("yes"), Some(&3));
        assert_eq!(q.ground_truth.as_deref(), Some("none"));
        assert!(parse_quality(b"[]").is_err());
    }

    #[test]
    fn a_full_cut_loads_every_layer() {
        let lib = TempDir::new("cut-full");
        let cut = lib.path.join("ep");
        write_with_manifest(
            &cut.join("audio/derived"),
            "manifest.json",
            &[("hits.json", &fixture("fr-hits.json")), ("language_events.json", &fixture("fr-events.json")), ("quality.json", QUALITY)],
        );
        write(&cut, "review/preview/peaks.json", &fixture("peaks-100-160.json"));
        write(&cut, "review/preview/proxy.mp4", "not a real video");
        write(&cut, "status.json", "{\"format\":\"pipeline.status/1\",\"stages\":{\"audio.rebuild\":{\"state\":\"done\"}}}");
        let d = load_cut_detail(&cut);
        assert_eq!(d.summary.derived, DerivedState::Verified);
        assert!(d.problems.is_empty(), "{:?}", d.problems);
        assert!(d.hits.is_some() && d.events.is_some() && d.quality.is_some());
        assert!(d.summary.has_quality);
        let peaks = d.peaks.expect("peaks");
        assert_eq!(peaks.duration_ms, Some(60_000));
        // the file declares how many bins it holds; every one must come through
        let declared = serde_json::from_str::<serde_json::Value>(&fixture("peaks-100-160.json")).ok().and_then(|v| v["samples"].as_u64());
        assert_eq!(declared, u64::try_from(peaks.values.len()).ok());
        assert!(d.preview.proxy.is_some() && d.preview.sprite.is_none());
        assert_eq!(d.stages.len(), 1);
    }

    #[test]
    fn a_broken_set_loads_with_problems_and_no_machine_data() {
        let lib = TempDir::new("cut-broken");
        let cut = lib.path.join("ep");
        write_with_manifest(&cut.join("audio/derived"), "manifest.json", &[("hits.json", "[]"), ("language_events.json", "{}")]);
        let d = load_cut_detail(&cut);
        assert!(matches!(d.summary.derived, DerivedState::Incomplete(_)));
        assert!(
            d.problems.iter().any(|p| p.starts_with("hits.json:")) && d.problems.iter().any(|p| p.starts_with("language_events.json:")),
            "{:?}",
            d.problems
        );
    }

    #[test]
    fn visual_hits_need_their_own_verifying_manifest() {
        let lib = TempDir::new("cut-visual");
        let cut = lib.path.join("ep");
        let derived = cut.join("audio/derived");
        write_with_manifest(&derived, "manifest.json", &[("hits.json", &fixture("en-hits.json")), ("language_events.json", &fixture("en-events.json"))]);
        let visual = r#"{"format":"pipeline.visual_hits/1","lang":"en","model":"m","groups":[{"id":"vhit_abc123","category":"sex.kissing_romance","start":10.0,"end":12.0,"tier":2,"count":2,"status":"review","status_basis":"visual","restricted":false,"entries":["siglip:kissing"],"score":0.42,"label":"kissing"}]}"#;
        write(&derived, "visual_hits.json", visual);
        // no manifest yet: not shown, and it is a problem because the file exists
        let d = load_cut_detail(&cut);
        assert!(d.visual_hits.is_none() && d.problems.iter().any(|p| p.starts_with("visual hits:")), "{:?}", d.problems);
        // with a manifest that verifies the groups appear
        write_with_manifest(&derived, "visual_hits.manifest.json", &[("visual_hits.json", visual)]);
        let d = load_cut_detail(&cut);
        let g = d.visual_hits.as_ref().and_then(|l| l.groups.first()).expect("visual group");
        assert_eq!((g.id.as_deref(), g.tier, g.label.as_deref()), (Some("vhit_abc123"), Some(2), Some("kissing")));
        assert_eq!(g.score, Some(0.42));
        assert!(d.problems.is_empty(), "{:?}", d.problems);
    }

    #[test]
    fn a_hostile_waveform_is_refused_not_trusted() {
        let lib = TempDir::new("cut-peaks");
        let cut = lib.path.join("ep");
        write(&cut, "review/preview/peaks.json", "{\"duration\":-3,\"peaks\":[0.5,-1,\"x\",1.5]}");
        let d = load_cut_detail(&cut);
        let p = d.peaks.expect("peaks load");
        assert_eq!(p.duration_ms, None);
        assert_eq!(p.values, [0.5, 0.0, 0.0, 1.5]);
        write(&cut, "review/preview/peaks.json", "{\"duration\":1}");
        assert!(load_cut_detail(&cut).problems.iter().any(|p| p.contains("no peaks list")));
    }

    #[test]
    fn a_folder_with_nothing_loads_empty() {
        let lib = TempDir::new("cut-empty");
        let d = load_cut_detail(&lib.path);
        assert_eq!(d.summary.derived, DerivedState::Absent);
        assert!(d.problems.is_empty() && d.hits.is_none() && d.stages.is_empty());
    }
}
