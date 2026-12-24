//! Review commands: the human annotation layer over one cut's review files.
//!
//! Everything here is a registered engine command so the UI, CLI, control channel and MCP can all
//! make and list annotations. Only `<cut>/review/**` is written, through `afif-review`'s atomic
//! store; a cut's `audio/**` is never read here. The panel supplies the hit's masked summary (span,
//! topic, tier and durable ref), which came from `afif-library` behind its manifest gate.

use std::path::PathBuf;

use afif_review::{AnnotationPatch, AnnotationStore, new_annotation_id};
use serde_json::{Value, json};

pub mod apply;
pub mod ingest;
pub mod patch;
pub mod peaks;
pub mod shots;

pub use peaks::PeaksJob;
pub(crate) use peaks::{peaks_probe_duration, peaks_run};

/// Most recently opened cuts kept as write roots; opening a 17th evicts the oldest.
const MAX_REVIEW_WRITE_ROOTS: usize = 16;

use crate::commands::bad;
use crate::{Result, Session};

pub(crate) fn cut_dir(p: &Value) -> crate::Result<PathBuf> {
    let Some(cut_arg) = p.get("cutDir").and_then(Value::as_str) else {
        return Err(bad("review", "need cutDir"));
    };
    let cut = PathBuf::from(cut_arg);
    if !cut.is_dir() || !cut.join("review").is_dir() {
        return Err(bad("review", "cutDir must be a cut folder with a review directory"));
    }
    Ok(cut)
}

/// Write-layer confinement: every engine write that receives a cut directory must stay inside the
/// explicit automation write root (the `--automation-write-root` / `FILMCRAFT_AUTOMATION_WRITE_ROOT`
/// value). Reads use [`cut_dir`] and are not confined.
pub(crate) fn write_dir(s: &Session, p: &Value) -> crate::Result<PathBuf> {
    let cut = cut_dir(p)?;
    let canonical = cut.canonicalize().unwrap_or_else(|_| cut.clone());
    let explicit = s.automation_write_root.as_ref().is_some_and(|root| canonical.starts_with(root.canonicalize().unwrap_or_else(|_| root.clone())));
    // An opened cut is its own root: equality, never a prefix, so a sibling or its parent is refused.
    let opened = s.review_write_roots.iter().any(|root| root == &canonical);
    if !explicit && !opened {
        return Err(bad("review", format!("write refused: {} is not an opened Review cut and is outside the automation write root", cut.display())));
    }
    Ok(cut)
}

/// Register a cut opened in the Review panel as the only review-write root it grants. Called through
/// the command registry so the UI and the control channel use the same state change.
pub(crate) fn open_cut(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.openCut";
    let Some(arg) = p.get("cutDir").and_then(Value::as_str) else {
        return Err(bad(CMD, "need cutDir"));
    };
    let path = PathBuf::from(arg);
    // The same predicate the library scan uses, not merely a folder with a review dir.
    if !path.is_dir() || !afif_library::scan::is_cut_dir(&path) {
        return Err(bad(CMD, "cutDir must be a cut folder with audio/derived hits"));
    }
    let canonical = path.canonicalize().map_err(|e| bad(CMD, e.to_string()))?;
    // An explicit root only ever narrows: a cut outside it must not become writable.
    if let Some(root) = s.automation_write_root.as_ref()
        && !canonical.starts_with(root.canonicalize().unwrap_or_else(|_| root.clone()))
    {
        return Err(bad(CMD, format!("write refused: {} is outside the automation write root", path.display())));
    }
    if !s.review_write_roots.contains(&canonical) {
        if s.review_write_roots.len() >= MAX_REVIEW_WRITE_ROOTS {
            s.review_write_roots.remove(0);
        }
        s.review_write_roots.push(canonical.clone());
    }
    Ok(json!({"cutDir": canonical.to_string_lossy()}))
}

/// Read the cut's annotations and the validator's result. A query: writes nothing.
pub(crate) fn annotations(_s: &mut Session, p: &Value) -> Result<Value> {
    let cut = cut_dir(p)?;
    let now = now_ms();
    let store = AnnotationStore::load(&cut, now).map_err(|e| bad("review.annotations", e.to_string()))?;
    let list = serde_json::to_value(&store.file().annotations).map_err(|e| bad("review.annotations", e.to_string()))?;
    let issues: Vec<Value> =
        afif_review::validate::validate(store.file(), afif_review::validate::IncludeUnvalidated::No, None, &afif_library::restricted_checker(&cut))
            .into_iter()
            .map(|i| {
                json!({
                    "severity": if i.severity == afif_review::validate::Severity::Error { "error" } else { "warning" },
                    "code": i.code,
                    "message": i.message,
                    "annotationId": i.annotation_id,
                })
            })
            .collect();
    Ok(json!({"annotations": list, "issues": issues}))
}

/// Edit one annotation's topic, text, tags or modality. One `update` history op, validated by the
/// store's patch rules (≤140-char description, closed tag list, F5 locale template).
pub(crate) fn update_annotation(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.updateAnnotation";
    let cut = write_dir(s, p)?;
    let Some(id) = p.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(bad(CMD, "need id: the annotation to edit"));
    };
    let locale = p.get("locale").and_then(Value::as_str).unwrap_or("en").to_string();
    let patch = AnnotationPatch {
        cut_locale: locale,
        slug: p.get("topic").and_then(Value::as_str).map(str::to_string),
        tier: p.get("tier").and_then(Value::as_u64).and_then(|n| u8::try_from(n).ok()),
        count: match p.get("count") {
            None | Some(Value::Null) => None,
            Some(v) => Some(Some(v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad(CMD, "count must be a non-negative integer"))?)),
        },
        description_en: p.get("description_en").and_then(Value::as_str).map(str::to_string),
        description_fr: p.get("description_fr").and_then(Value::as_str).map(str::to_string),
        detail_en: p.get("detail_en").and_then(Value::as_str).map(str::to_string),
        detail_fr: p.get("detail_fr").and_then(Value::as_str).map(str::to_string),
        modality: p.get("modality").and_then(Value::as_str).unwrap_or("").to_string(),
        modality_override: p.get("modality_override").and_then(Value::as_bool).unwrap_or(false),
        tags: p.get("tags").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()),
        evidence: p.get("evidence").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()),
        ..AnnotationPatch::default()
    };
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad(CMD, e.to_string()))?;
    let outcome = store.update(id, &patch, now).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(after) = outcome.after else { return Err(bad(CMD, "the annotation was not updated")) };
    Ok(json!({"annotation": serde_json::to_value(after).map_err(|e| bad(CMD, e.to_string()))?}))
}

/// Set the workflow state. Warnwatch allows any valid state from any state; invalid states refused.
pub(crate) fn set_state(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.setState";
    let cut = write_dir(s, p)?;
    let Some(id) = p.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return Err(bad(CMD, "need id")) };
    let Some(text) = p.get("state").and_then(Value::as_str) else { return Err(bad(CMD, "need state")) };
    let Some(state) = afif_model::annotations::State::parse(text) else {
        return Err(bad(CMD, format!("invalid state {text:?}")));
    };
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad(CMD, e.to_string()))?;
    let outcome = store.set_state(id, state, now).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(after) = outcome.after else { return Err(bad(CMD, "the annotation was not updated")) };
    Ok(json!({"annotation": serde_json::to_value(after).map_err(|e| bad(CMD, e.to_string()))?}))
}

/// Delete one annotation. The store's delete history line keeps `before`, so the evidence is not
/// lost and undo restores the whole annotation.
pub(crate) fn delete_annotation(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.deleteAnnotation";
    let cut = write_dir(s, p)?;
    let Some(id) = p.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return Err(bad(CMD, "need id")) };
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad(CMD, e.to_string()))?;
    let outcome = store.delete(id, now).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(before) = outcome.before else { return Err(bad(CMD, "the annotation was not deleted")) };
    Ok(json!({"deleted": serde_json::to_value(before).map_err(|e| bad(CMD, e.to_string()))?}))
}

/// Undo the newest annotation change, through the store's own history.
pub(crate) fn undo(s: &mut Session, p: &Value) -> Result<Value> {
    let cut = write_dir(s, p)?;
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad("review.undo", e.to_string()))?;
    let out = store.undo(now).map_err(|e| bad("review.undo", e.to_string()))?;
    Ok(json!({"undone": out.undone, "undoRef": out.undo_ref}))
}

/// Redo the newest undone annotation change.
pub(crate) fn redo(s: &mut Session, p: &Value) -> Result<Value> {
    let cut = write_dir(s, p)?;
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad("review.redo", e.to_string()))?;
    let out = store.redo(now).map_err(|e| bad("review.redo", e.to_string()))?;
    Ok(json!({"redone": out.redone_undo, "redoRef": out.redo_ref}))
}

fn ms_param(p: &Value, key: &str) -> crate::Result<i64> {
    ms_param_for("review.setSpan", p, key)
}

/// A non-negative whole number of milliseconds from `p[key]`; errors name `cmd`.
fn ms_param_for(cmd: &str, p: &Value, key: &str) -> crate::Result<i64> {
    let Some(v) = p.get(key) else { return Err(bad(cmd, format!("need {key}: an integer number of milliseconds"))) };
    if v.as_f64().is_none_or(|f| !f.is_finite()) || !v.is_i64() {
        return Err(bad(cmd, format!("{key} must be a finite integer, not {v}")));
    }
    let Some(ms) = v.as_i64() else { return Err(bad(cmd, format!("{key} is out of range"))) };
    if ms < 0 {
        return Err(bad(cmd, format!("{key} must not be negative")));
    }
    Ok(ms)
}

/// Validate and snap a span at the WC1 frame boundary. W11: an inverted or shorter-than-one-frame
/// span is **refused**, not silently swapped — the evidence hit decides which way it should go.
fn snapped_span(s: &Session, start_ms: i64, end_ms: i64) -> crate::Result<[i64; 2]> {
    snapped_span_for("review.setSpan", s, start_ms, end_ms)
}

/// [`snapped_span`], with errors that name `cmd`.
fn snapped_span_for(cmd: &str, s: &Session, start_ms: i64, end_ms: i64) -> crate::Result<[i64; 2]> {
    if end_ms.saturating_sub(start_ms) > 86_400_000 {
        return Err(bad(cmd, "span is longer than 24 hours"));
    }
    let rate = s.sequence_rate();
    let Some(fps) = afif_time::Fps::new(u32::try_from(rate.num).unwrap_or(0), u32::try_from(rate.den).unwrap_or(0)) else {
        return Err(bad(cmd, "the sequence has no valid frame rate"));
    };
    let start_frame = fps.ms_to_frame(start_ms);
    let end_frame = fps.ms_to_frame(end_ms);
    if end_frame <= start_frame {
        return Err(bad(cmd, format!("span [{start_ms}, {end_ms}] must be at least one frame long and start before end")));
    }
    let mut end = fps.frame_to_ms(end_frame);
    if let Some(seq) = s.active_sequence() {
        let secs = seq.duration().seconds();
        let duration_ms = if secs.is_finite() && secs >= 0.0 { (secs * 1000.0) as i64 } else { i64::MAX };
        if duration_ms > 0 && end > duration_ms {
            end = fps.frame_to_ms(fps.ms_to_frame(duration_ms));
        }
    }
    if fps.ms_to_frame(end) <= start_frame {
        return Err(bad(cmd, "span would end before the sequence does"));
    }
    Ok([fps.frame_to_ms(start_frame), end])
}

fn set_span_impl(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.setSpan";
    let cut = write_dir(s, p)?;
    let Some(id) = p.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(bad(CMD, "need id: the annotation to retime"));
    };
    let start = ms_param(p, "start_ms")?;
    let end = ms_param(p, "end_ms")?;
    let span = snapped_span(s, start, end)?;
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad(CMD, e.to_string()))?;
    let patch = AnnotationPatch { span_ms: Some(span), ..AnnotationPatch::default() };
    let outcome = store.update(id, &patch, now).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(after) = outcome.after else { return Err(bad(CMD, "the annotation was not updated")) };
    let annotation = serde_json::to_value(after).map_err(|e| bad(CMD, e.to_string()))?;
    Ok(json!({"annotation": annotation}))
}

/// One registered write for a retime: validates, snaps, stores and appends one history line.
pub(crate) fn set_span(s: &mut Session, p: &Value) -> Result<Value> {
    set_span_impl(s, p)
}

/// Move one edge (or both) by whole frames, then go through the same one-step write.
pub(crate) fn nudge_span(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.nudgeSpan";
    let cut = write_dir(s, p)?;
    let Some(id) = p.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(bad(CMD, "need id: the annotation to nudge"));
    };
    let edge = p.get("edge").and_then(Value::as_str).unwrap_or("both");
    if !matches!(edge, "start" | "end" | "both") {
        return Err(bad(CMD, "edge must be start, end or both"));
    }
    let Some(frames) = p.get("frames").and_then(Value::as_i64) else { return Err(bad(CMD, "need frames: a whole number of frames")) };
    let now = now_ms();
    let store = AnnotationStore::load(&cut, now).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(ann) = store.get(id) else { return Err(bad(CMD, format!("annotation {id:?} not found"))) };
    let rate = s.sequence_rate();
    let Some(fps) = afif_time::Fps::new(u32::try_from(rate.num).unwrap_or(0), u32::try_from(rate.den).unwrap_or(0)) else {
        return Err(bad(CMD, "the sequence has no valid frame rate"));
    };
    let frame_ms = fps.frame_to_ms(1).saturating_sub(fps.frame_to_ms(0));
    let delta = frames.saturating_mul(frame_ms);
    let [start, end] = ann.span_ms;
    let (start, end) = match edge {
        "start" => (start.saturating_add(delta), end),
        "end" => (start, end.saturating_add(delta)),
        _ => (start.saturating_add(delta), end.saturating_add(delta)),
    };
    set_span_impl(s, &json!({"cutDir": cut.to_string_lossy(), "id": id, "start_ms": start, "end_ms": end}))
}

/// Create one annotation from a review-list hit. One topic, the hit's span, and a `hit:` evidence
/// ref that survives pipeline re-runs (the pipeline's carry-over id is never re-minted).
pub(crate) fn make_annotation(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.makeAnnotation";
    let cut = write_dir(s, p)?;
    let Some(hit_id) = p.get("hitRef").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(bad(CMD, "need hitRef: a hit group's durable id, e.g. hit_1234abcd"));
    };
    let Some(topic) = p.get("topic").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(bad(CMD, "need topic: a taxonomy slug or a hit category, e.g. profanity"));
    };
    // The pipeline's hit groups carry a short category ("profanity"); Warnwatch's annotations carry
    // the full spec slug. Resolve it here, once, for every caller of the command.
    let topic = afif_taxonomy::slug_for_hit_category(topic).unwrap_or(topic);
    let Some(tier) = p.get("tier").and_then(Value::as_u64).and_then(|n| u8::try_from(n).ok()) else {
        return Err(bad(CMD, "need tier 1–4"));
    };
    let Some(start_ms) = p.get("startMs").and_then(Value::as_i64) else {
        return Err(bad(CMD, "need startMs"));
    };
    let Some(end_ms) = p.get("endMs").and_then(Value::as_i64) else {
        return Err(bad(CMD, "need endMs"));
    };
    let count = match p.get("count") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad(CMD, "count must be a non-negative integer"))?;
            Some(Some(n))
        }
    };
    let evidence = if hit_id.starts_with("hit:") { hit_id.to_string() } else { format!("hit:{hit_id}") };
    // Warnwatch's description is the topic's own label. Refuse a topic whose label would break the
    // 140-char export cap before anything is written.
    let locale = p.get("locale").and_then(Value::as_str).unwrap_or("en");
    let description = afif_review::template::description_for(topic, locale);
    if description.chars().count() > afif_taxonomy::MAX_DESCRIPTION_CHARS {
        return Err(bad(CMD, "the topic's description is longer than the 140 character cap"));
    }

    let patch = AnnotationPatch {
        cut_locale: locale.to_string(),
        span_ms: Some([start_ms, end_ms]),
        slug: Some(topic.to_string()),
        tier: Some(tier),
        count,
        evidence: Some(vec![evidence]),
        ..AnnotationPatch::default()
    };
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad(CMD, e.to_string()))?;
    let id = new_annotation_id(now);
    let outcome = store.create(&patch, id, now).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(after) = outcome.after else {
        return Err(bad(CMD, "the annotation was not created"));
    };
    let annotation = serde_json::to_value(after).map_err(|e| bad(CMD, e.to_string()))?;
    Ok(json!({"annotation": annotation}))
}

/// Create one annotation with no suggestion behind it: a span and a topic, nothing else.
///
/// The afif-review create rules do the rest, so a hand-made annotation is the same shape as one made
/// from a hit: state `draft`, no evidence links, the topic's label as the description in the cut's
/// locale, one `create` line in the history. The tier defaults to 2, Warnwatch Studio's
/// new-annotation severity; a caller may pass `tier` 1–4. The topic must be a full
/// taxonomy slug (no short hit category). A span that ends after the cut is refused, not clamped:
/// only the span the panel *proposes* is clamped (see [`default_span_ms`]).
///
/// The cut's length is the open sequence's (the cut's proxy), else the caller's `cutDurationMs`.
pub(crate) fn create_annotation(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.createAnnotation";
    let cut = write_dir(s, p)?;
    let Some(topic) = p.get("topic").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) else {
        return Err(bad(CMD, "need topic: a full taxonomy slug such as language.profanity"));
    };
    if !afif_taxonomy::exists(topic) {
        return Err(bad(CMD, format!("unknown topic {topic:?}: use a full taxonomy slug such as language.profanity")));
    }
    let start_ms = ms_param_for(CMD, p, "startMs")?;
    let end_ms = ms_param_for(CMD, p, "endMs")?;
    if end_ms <= start_ms {
        return Err(bad(CMD, format!("endMs ({end_ms}) must be after startMs ({start_ms})")));
    }
    let fps = sequence_fps(CMD, s)?;
    let Some(duration_ms) = cut_duration_ms(s, p) else {
        return Err(bad(CMD, "the cut's length is unknown: open its sequence, or pass cutDurationMs"));
    };
    // Compared in frames, not milliseconds. The cut's length is truncated to a whole millisecond but a
    // frame start is rounded, so the span the panel proposes at the very end of the cut can be 1 ms
    // "too long" by the clock and exactly the last frame by the grid.
    if fps.ms_to_frame(end_ms) > fps.ms_to_frame(duration_ms) {
        return Err(bad(CMD, format!("span [{start_ms}, {end_ms}] ends after the cut ({duration_ms} ms)")));
    }
    let span = snapped_span_for(CMD, s, start_ms, end_ms)?;
    // Warnwatch Studio's new-annotation draft starts at tier 2; a caller may choose 1-4 instead.
    let tier = match p.get("tier") {
        None => 2,
        Some(v) => u8::try_from(v.as_u64().ok_or_else(|| bad(CMD, "tier must be 1-4"))?)
            .ok()
            .filter(|t| (1..=4).contains(t))
            .ok_or_else(|| bad(CMD, "tier must be 1-4"))?,
    };
    // Never English by default: the description template is filled in the cut's own language only (F5).
    let Some(locale) = cut_locale(&cut, p) else {
        return Err(bad(CMD, "the cut's language is unknown: pass locale (en or fr), or rebuild the cut's derived files"));
    };
    let patch = AnnotationPatch { cut_locale: locale, span_ms: Some(span), slug: Some(topic.to_string()), tier: Some(tier), ..AnnotationPatch::default() };
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad(CMD, e.to_string()))?;
    let id = new_annotation_id(now);
    let outcome = store.create(&patch, id, now).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(after) = outcome.after else {
        return Err(bad(CMD, "the annotation was not created"));
    };
    let annotation = serde_json::to_value(after).map_err(|e| bad(CMD, e.to_string()))?;
    Ok(json!({"annotation": annotation}))
}

/// The sequence's frame rate as an exact rate; an error naming `cmd` when it has none.
pub(crate) fn sequence_fps(cmd: &str, s: &Session) -> crate::Result<afif_time::Fps> {
    let rate = s.sequence_rate();
    afif_time::Fps::new(u32::try_from(rate.num).unwrap_or(0), u32::try_from(rate.den).unwrap_or(0))
        .ok_or_else(|| bad(cmd, "the sequence has no valid frame rate"))
}

/// The locale a new annotation's description is written in: the caller's `locale`, else the cut's own
/// language from its verified derived files. `None` when neither is known.
fn cut_locale(cut: &std::path::Path, p: &Value) -> Option<String> {
    let given = p.get("locale").and_then(Value::as_str).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
    given.or_else(|| afif_library::load_cut_detail(cut).summary.language)
}

/// The cut's length in milliseconds: the open sequence's, else `cutDurationMs` from the caller.
fn cut_duration_ms(s: &Session, p: &Value) -> Option<i64> {
    if let Some(seq) = s.active_sequence() {
        let secs = seq.duration().seconds();
        if secs.is_finite() && secs > 0.0 {
            return Some((secs * 1000.0) as i64);
        }
    }
    p.get("cutDurationMs").and_then(Value::as_i64).filter(|ms| *ms > 0)
}

/// The span a new annotation proposes when the reviewer chose none, on whole frames.
///
/// With In/Out marks (`marks_ms`: the In time and the *exclusive* end, i.e. the Out frame plus one
/// frame) it is the marked range. Without them it starts at the playhead and runs two seconds.
/// Either way it is clamped to the cut (`duration_ms`) and is at least one frame long. `None` when
/// the cut has no frames.
#[must_use]
pub fn default_span_ms(fps: afif_time::Fps, playhead_ms: i64, marks_ms: Option<[i64; 2]>, duration_ms: i64) -> Option<[i64; 2]> {
    const DEFAULT_LEN_MS: i64 = 2_000;
    let frames = fps.ms_to_frame(duration_ms);
    if frames < 1 {
        return None;
    }
    let (first, end_frame) = match marks_ms {
        Some([start, end]) => (fps.ms_to_frame(start), fps.ms_to_frame(end)),
        None => {
            let start = fps.ms_to_frame(playhead_ms);
            (start, fps.ms_to_frame(fps.frame_to_ms(start).saturating_add(DEFAULT_LEN_MS)))
        }
    };
    let start = first.clamp(0, frames - 1);
    let end = end_frame.clamp(start + 1, frames);
    Some([fps.frame_to_ms(start), fps.frame_to_ms(end)])
}

pub(crate) fn now_ms() -> i64 {
    i64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    use afif_model::annotations::AnnotationsFile;
    use serde_json::{Value, json};

    use super::{
        annotations, create_annotation, default_span_ms, delete_annotation, export_classification, make_annotation, nudge_span, redo, set_span, set_state,
        undo, update_annotation,
    };
    use crate::Session;

    fn copy_dir(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let to = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &to);
            } else {
                fs::copy(entry.path(), to).unwrap();
            }
        }
    }

    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    walk(root, &path, out);
                } else {
                    out.insert(path.strip_prefix(root).unwrap().to_path_buf(), fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    #[test]
    fn a_hit_becomes_one_warnwatch_annotation_without_touching_other_cut_files() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-review-{nanos}"));
        let cut = root.join("cut");
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &cut);
        let before = snapshot(&cut);
        let before_file: AnnotationsFile = serde_json::from_slice(&before[Path::new("review/annotations.json")]).unwrap();

        let params = json!({
            "cutDir": cut.to_str().unwrap(),
            "hitRef": "hit_288dc9c1",
            "startMs": 825_170,
            "endMs": 827_410,
            "topic": "profanity",
            "tier": 1,
            "count": 2,
            "locale": "fr",
        });
        let mut session = Session::default();
        let result = make_annotation(&mut session, &params).unwrap();
        let ann = &result["annotation"];
        assert_eq!(ann["topic"]["slug"], "language.profanity");
        assert_eq!(ann["evidence"][0], "hit:hit_288dc9c1");
        assert_eq!(ann["span_ms"][0], 825_170);
        assert_eq!(ann["span_ms"][1], 827_410);
        assert_eq!(ann["state"], "draft");
        for text in ann["description"].as_object().unwrap().values().filter_map(|v| v.as_str()) {
            assert!(text.chars().count() <= 140, "{text}");
        }
        assert_eq!(ann["description"]["fr"], json!("Jurons et langage grossier"));
        assert!(ann["description"].get("en").is_none_or(Value::is_null), "the other locale stays pending");

        let after = snapshot(&cut);
        for (rel, bytes) in &after {
            if !rel.starts_with("review") {
                assert_eq!(before.get(rel), Some(bytes), "a file outside review/ changed: {}", rel.display());
            }
        }
        let after_bytes = fs::read(cut.join("review/annotations.json")).unwrap();
        let after_file: AnnotationsFile = serde_json::from_slice(&after_bytes).unwrap();
        assert_eq!(after_file.annotations.len(), before_file.annotations.len() + 1);
        assert_eq!(after_file.annotations[..before_file.annotations.len()], before_file.annotations[..]);

        let listed = annotations(&mut session, &json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        assert_eq!(listed["annotations"].as_array().unwrap().len(), after_file.annotations.len());

        let history_params = json!({"cutDir": cut.to_str().unwrap()});
        undo(&mut session, &history_params).unwrap();
        let undone: AnnotationsFile = serde_json::from_slice(&fs::read(cut.join("review/annotations.json")).unwrap()).unwrap();
        assert_eq!(undone.annotations.len(), before_file.annotations.len(), "undo removes the new annotation");
        redo(&mut session, &history_params).unwrap();
        let redone: AnnotationsFile = serde_json::from_slice(&fs::read(cut.join("review/annotations.json")).unwrap()).unwrap();
        assert_eq!(redone.annotations.len(), after_file.annotations.len(), "redo restores the new annotation");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_visual_hit_keeps_its_spec_topic_and_tier() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-review-visual-{nanos}"));
        let cut = root.join("cut");
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &cut);
        let params = json!({
            "cutDir": cut.to_str().unwrap(),
            "hitRef": "vhit_633e1a8201e1",
            "startMs": 2_080_000,
            "endMs": 2_081_000,
            "topic": "substances.smoking_vaping",
            "tier": 2,
            "locale": "fr",
        });
        let mut session = Session::default();
        let result = make_annotation(&mut session, &params).unwrap();
        assert_eq!(result["annotation"]["topic"]["slug"], "substances.smoking_vaping");
        assert_eq!(result["annotation"]["topic"]["tier"], 2);
        assert_eq!(result["annotation"]["evidence"][0], "hit:vhit_633e1a8201e1");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn set_span_validates_snaps_and_keeps_one_undo_step() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-retime-{nanos}"));
        let cut = root.join("cut");
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &cut);
        let ann_path = cut.join("review/annotations.json");
        let before: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        let target = before.annotations[0].id.clone();
        let session = &mut Session::default();
        let params = |start: i64, end: i64| json!({"cutDir": cut.to_str().unwrap(), "id": target, "start_ms": start, "end_ms": end});

        // W11: inverted, zero-length, negative and implausible spans are refused, with no write.
        for (start, end) in [(200_000_i64, 100_000_i64), (100_000, 100_000), (-1, 100_000), (0, i64::MAX)] {
            let err = set_span(session, &params(start, end)).unwrap_err();
            assert!(!err.to_string().is_empty(), "the error must be actionable");
            let now: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
            assert_eq!(now.annotations, before.annotations, "a refused retime must change nothing");
        }

        let fps = afif_time::Fps::new(24_000, 1_001).unwrap_or(afif_time::Fps::FPS_24);
        let result = set_span(session, &params(142_090, 147_200)).unwrap();
        let span = result["annotation"]["span_ms"].as_array().unwrap();
        let start = span[0].as_i64().unwrap();
        let end = span[1].as_i64().unwrap();
        assert_eq!([start, end], [fps.frame_to_ms(fps.ms_to_frame(142_090)), fps.frame_to_ms(fps.ms_to_frame(147_200))]);
        assert!(fps.ms_to_frame(end) > fps.ms_to_frame(start), "at least one frame");
        let after: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        assert_eq!(after.annotations.len(), before.annotations.len());
        for (a, b) in after.annotations.iter().zip(&before.annotations) {
            if a.id == target {
                assert_eq!(a.span_ms, [start, end]);
                assert_eq!(a.topic, b.topic);
                assert_eq!(a.evidence, b.evidence);
            } else {
                assert_eq!(a, b, "an annotation that was not edited must stay identical");
            }
        }

        let history = json!({"cutDir": cut.to_str().unwrap()});
        // A fresh session proves undo works after a reload from disk.
        let reloaded = &mut Session::default();
        undo(reloaded, &history).unwrap();
        let undone: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        assert_eq!(undone.annotations[0].span_ms, before.annotations[0].span_ms);
        redo(reloaded, &history).unwrap();
        let redone: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        assert_eq!(redone.annotations[0].span_ms, [start, end]);

        let nudged = nudge_span(reloaded, &json!({"cutDir": cut.to_str().unwrap(), "id": target, "edge": "end", "frames": 3})).unwrap();
        let nudge_span_ms = nudged["annotation"]["span_ms"].as_array().unwrap();
        assert_eq!(nudge_span_ms[1].as_i64().unwrap(), fps.frame_to_ms(fps.ms_to_frame(end) + 3));
        undo(reloaded, &history).unwrap();
        let back: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        assert_eq!(back.annotations[0].span_ms, [start, end], "a nudge is one undo step");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inspector_edits_are_one_history_op_and_retime_keeps_the_state() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-inspector-{nanos}"));
        let cut = root.join("cut");
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &cut);
        let ann_path = cut.join("review/annotations.json");
        let before: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        let id = before.annotations[0].id.clone();
        let s = &mut Session::default();
        let base = json!({"cutDir": cut.to_str().unwrap(), "id": id});

        let validated = set_state(s, &json!({"cutDir": cut.to_str().unwrap(), "id": id, "state": "validated"})).unwrap();
        assert_eq!(validated["annotation"]["state"], "validated");
        assert!(validated["annotation"]["reviewed_ms"].as_i64().is_some());
        assert!(set_state(s, &json!({"cutDir": cut.to_str().unwrap(), "id": id, "state": "nonsense"})).is_err());

        // Warnwatch does not reset a validated annotation on retime; only stale evidence asks for a
        // re-check, and that is a manual state change.
        let retimed = set_span(s, &json!({"cutDir": cut.to_str().unwrap(), "id": id, "start_ms": 825_170, "end_ms": 827_410})).unwrap();
        assert_eq!(retimed["annotation"]["state"], "validated", "retime must not change the state");

        let mut long = base.clone();
        long["description_en"] = json!("x".repeat(141));
        assert!(update_annotation(s, &long).is_err(), "the 140 character cap is enforced");

        let mut edit = base.clone();
        edit["description_fr"] = json!("Une description écrite à la main.");
        let edited = update_annotation(s, &edit).unwrap();
        assert_eq!(edited["annotation"]["description"]["fr"], "Une description écrite à la main.");
        assert_eq!(edited["annotation"]["topic"]["slug"], before.annotations[0].topic.slug);

        let deleted = delete_annotation(s, &base).unwrap();
        assert_eq!(deleted["deleted"]["evidence"], json!(before.annotations[0].evidence));
        undo(s, &json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        let restored: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        let found = restored.annotations.iter().find(|a| a.id == id).expect("undo restores the deleted annotation");
        assert_eq!(found.evidence, before.annotations[0].evidence, "evidence survives delete + undo");
        for a in &restored.annotations {
            if a.id != id {
                let original = before.annotations.iter().find(|b| b.id == a.id).unwrap();
                assert_eq!(a, original, "untouched annotation stays identical");
            }
        }
        let issues = annotations(s, &json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        assert!(issues["issues"].is_array(), "the validator result is inline");
        fs::remove_dir_all(&root).unwrap();
    }

    /// The S01E04 cut's length, truncated to a whole millisecond the way `cut_duration_ms` does.
    const CUT_MS: i64 = 3_013_260;

    fn grid() -> afif_time::Fps {
        afif_time::Fps::new(24_000, 1_001).unwrap_or(afif_time::Fps::FPS_24)
    }

    fn fixture_cut(tag: &str) -> (PathBuf, PathBuf) {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-create-{tag}-{nanos}"));
        let cut = root.join("cut");
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &cut);
        (root, cut)
    }

    fn create_params(cut: &Path, start: i64, end: i64) -> Value {
        json!({"cutDir": cut.to_str().unwrap(), "topic": "violence.fighting", "startMs": start, "endMs": end, "locale": "fr", "cutDurationMs": CUT_MS})
    }

    fn ops_files(cut: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(cut.join("review/history"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("ops-") && n.ends_with(".jsonl")))
            .collect();
        files.sort();
        files
    }

    fn ops_line_count(cut: &Path) -> usize {
        ops_files(cut).iter().map(|p| fs::read_to_string(p).unwrap().lines().filter(|l| !l.trim().is_empty()).count()).sum()
    }

    /// The history line that records `id` as a change.
    fn history_line_for(cut: &Path, id: &str) -> Option<Value> {
        ops_files(cut)
            .iter()
            .flat_map(|p| fs::read_to_string(p).unwrap().lines().map(str::to_string).collect::<Vec<_>>())
            .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
            .find(|v| v["id"] == id)
    }

    #[test]
    fn a_hand_made_annotation_is_a_draft_with_no_evidence_in_the_cuts_locale() {
        let (root, cut) = fixture_cut("make");
        let before = snapshot(&cut);
        let before_file: AnnotationsFile = serde_json::from_slice(&before[Path::new("review/annotations.json")]).unwrap();
        let lines_before = ops_line_count(&cut);
        let mut session = Session::default();

        let result = create_annotation(&mut session, &create_params(&cut, 100_000, 102_000)).unwrap();
        let ann = &result["annotation"];
        let id = ann["id"].as_str().unwrap().to_string();
        assert!(id.starts_with("ann_"), "{id}");
        assert_eq!(ann["topic"]["slug"], "violence.fighting");
        assert_eq!(ann["topic"]["tier"], 2, "the default is Warnwatch Studio's new-annotation tier");
        assert_eq!(ann["state"], "draft");
        assert_eq!(ann["evidence"], json!([]), "no suggestion behind it, so no evidence links");
        assert_eq!(ann["description"]["fr"], "Coups de poing, slapstick, combat à mains nues");
        assert!(ann["description"].get("en").is_none_or(Value::is_null), "the other locale stays pending");
        let grid = grid();
        for (i, wanted) in [100_000_i64, 102_000].into_iter().enumerate() {
            let got = ann["span_ms"][i].as_i64().unwrap();
            assert_eq!(grid.snap_ms(got), got, "a span edge sits on a frame start");
            assert!((got - wanted).abs() <= grid.frame_to_ms(1), "{got} is within a frame of {wanted}");
        }

        // The write touched review/ and nothing else.
        for (rel, bytes) in &snapshot(&cut) {
            if !rel.starts_with("review") {
                assert_eq!(before.get(rel), Some(bytes), "a file outside review/ changed: {}", rel.display());
            }
        }
        // One new annotation; every other annotation is exactly what it was.
        let file: AnnotationsFile = serde_json::from_slice(&fs::read(cut.join("review/annotations.json")).unwrap()).unwrap();
        assert_eq!(file.annotations.len(), before_file.annotations.len() + 1);
        assert_eq!(file.annotations[..before_file.annotations.len()], before_file.annotations[..]);

        // One history line, in Warnwatch's create form: op create, no before, the annotation as after.
        assert_eq!(ops_line_count(&cut), lines_before + 1, "exactly one history line");
        let line = history_line_for(&cut, &id).expect("a history line records the create");
        assert_eq!(line["op"], "create");
        assert!(line.get("before").is_none_or(Value::is_null));
        assert_eq!(line["after"]["id"], id);
        assert_eq!(line["after"]["topic"]["slug"], "violence.fighting");
        assert!(line.get("undoOf").is_none_or(Value::is_null) && line.get("redoOf").is_none_or(Value::is_null));

        // The list command sees it, and undo then redo take it out and bring it back.
        let history = json!({"cutDir": cut.to_str().unwrap()});
        let listed = annotations(&mut session, &history).unwrap();
        assert!(listed["annotations"].as_array().unwrap().iter().any(|a| a["id"] == id));
        undo(&mut session, &history).unwrap();
        let undone: AnnotationsFile = serde_json::from_slice(&fs::read(cut.join("review/annotations.json")).unwrap()).unwrap();
        assert_eq!(undone.annotations, before_file.annotations, "undo removes exactly the new annotation");
        redo(&mut session, &history).unwrap();
        let redone: AnnotationsFile = serde_json::from_slice(&fs::read(cut.join("review/annotations.json")).unwrap()).unwrap();
        assert_eq!(redone.annotations.len(), before_file.annotations.len() + 1);
        assert!(redone.annotations.iter().any(|a| a.id == id), "redo brings it back");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn create_refuses_bad_input_and_changes_nothing() {
        let (root, cut) = fixture_cut("refuse");
        let before = snapshot(&cut);
        let mut session = Session::default();
        let base = create_params(&cut, 100_000, 102_000);
        let with = |key: &str, value: Value| {
            let mut p = base.clone();
            p[key] = value;
            p
        };
        let without = |key: &str| {
            let mut p = base.clone();
            p.as_object_mut().unwrap().remove(key);
            p
        };
        let cases: Vec<(&str, Value, &str)> = vec![
            ("an unknown topic", with("topic", json!("language.nope")), "unknown topic"),
            ("a short hit category is not a slug", with("topic", json!("profanity")), "unknown topic"),
            ("no topic", without("topic"), "need topic"),
            ("a blank topic", with("topic", json!("  ")), "need topic"),
            ("end equal to start", with("endMs", json!(100_000)), "must be after"),
            ("end before start", with("endMs", json!(50_000)), "must be after"),
            ("a negative start", with("startMs", json!(-1)), "must not be negative"),
            ("a fractional start", with("startMs", json!(1.5)), "integer"),
            ("an end past the cut", with("endMs", json!(CUT_MS + 5_000)), "ends after the cut"),
            ("no cut length known", without("cutDurationMs"), "length is unknown"),
            ("no locale and no derived files to read one from", without("locale"), "language is unknown"),
        ];
        for (what, params, needle) in cases {
            let err = create_annotation(&mut session, &params).unwrap_err().to_string();
            assert!(err.contains(needle), "{what}: {err}");
        }
        assert_eq!(snapshot(&cut), before, "a refused create must not write anything");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_span_proposed_at_the_last_frame_is_accepted() {
        // 3_013_259 ms is a length whose last frame starts at 3_013_260 ms: a frame start is rounded and
        // the length is truncated, so the last frame ends 1 ms past the length. The panel must still be
        // able to annotate the span it proposes there.
        let cut_ms = CUT_MS - 1;
        let grid = grid();
        let frames = grid.ms_to_frame(cut_ms);
        let playhead = grid.frame_to_ms(frames - 1);
        let span = default_span_ms(grid, playhead, None, cut_ms).unwrap();
        assert_eq!(span, [grid.frame_to_ms(frames - 1), grid.frame_to_ms(frames)]);
        assert!(span[1] > cut_ms, "the case under test: the last frame ends past the truncated length");

        let (root, cut) = fixture_cut("last-frame");
        let mut params = create_params(&cut, span[0], span[1]);
        params["cutDurationMs"] = json!(cut_ms);
        let mut session = Session::default();
        let made = create_annotation(&mut session, &params).unwrap();
        assert_eq!(made["annotation"]["span_ms"], json!(span));
        // One frame further is really past the end, and refused.
        params["endMs"] = json!(grid.frame_to_ms(frames + 1));
        assert!(create_annotation(&mut session, &params).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_proposed_span_is_whole_frames_inside_the_cut_and_at_least_one_frame() {
        let grid = grid();
        let frames = grid.ms_to_frame(CUT_MS);
        let last = grid.frame_to_ms(frames);
        let one = grid.frame_to_ms(1);
        let on_grid = |ms: i64| grid.snap_ms(ms) == ms;

        // No marks: the playhead's frame, then two seconds.
        let [start, end] = default_span_ms(grid, 600_000, None, CUT_MS).unwrap();
        assert!(on_grid(start) && on_grid(end));
        assert!((start - 600_000).abs() <= one);
        assert!((end - start - 2_000).abs() <= one, "{start}..{end}");

        // Marks win and are taken as given (the end is exclusive), snapped onto the grid.
        assert_eq!(default_span_ms(grid, 0, Some([10_000, 20_000]), CUT_MS), Some([grid.snap_ms(10_000), grid.snap_ms(20_000)]));
        // An empty or inverted mark pair still gives one frame.
        for marks in [[20_000, 20_000], [20_000, 10_000]] {
            let [s, e] = default_span_ms(grid, 0, Some(marks), CUT_MS).unwrap();
            assert_eq!(grid.ms_to_frame(e) - grid.ms_to_frame(s), 1, "{marks:?}");
        }
        // Near the end the span is clamped to the cut; past it, to the last frame.
        let near = default_span_ms(grid, last - 500, None, CUT_MS).unwrap();
        assert_eq!(near[1], last);
        assert!(near[0] < near[1]);
        assert_eq!(default_span_ms(grid, last + 10_000, None, CUT_MS), Some([grid.frame_to_ms(frames - 1), last]));
        // A playhead before the start of the cut starts at frame 0.
        assert_eq!(default_span_ms(grid, -5_000, None, CUT_MS).map(|s| s[0]), Some(0));
        // A cut shorter than one frame has no span to propose.
        assert_eq!(default_span_ms(grid, 0, None, 0), None);
        assert_eq!(default_span_ms(grid, 0, None, 10), None);

        // Sweep: every playhead gives a valid span.
        for playhead in (-1_000..=CUT_MS + 5_000).step_by(12_347) {
            let [s, e] = default_span_ms(grid, playhead, None, CUT_MS).unwrap();
            assert!(on_grid(s) && on_grid(e) && s >= 0 && s < e && e <= last, "{playhead}: {s}..{e}");
        }
    }

    #[test]
    fn create_annotation_takes_an_explicit_tier_and_refuses_out_of_range() {
        let (root, cut) = fixture_cut("tier");
        let mut session = Session::default();
        let mut params = create_params(&cut, 100_000, 102_000);
        params["tier"] = json!(4);
        let ann = create_annotation(&mut session, &params).unwrap()["annotation"].clone();
        assert_eq!(ann["topic"]["tier"], 4);
        let before = annotations(&mut session, &json!({"cutDir": cut.to_str().unwrap()})).unwrap()["annotations"].as_array().unwrap().len();
        for tier in [0, 5, 9] {
            let mut bad = create_params(&cut, 110_000, 112_000);
            bad["tier"] = json!(tier);
            assert!(create_annotation(&mut session, &bad).is_err(), "tier {tier} is refused");
        }
        let after = annotations(&mut session, &json!({"cutDir": cut.to_str().unwrap()})).unwrap()["annotations"].as_array().unwrap().len();
        assert_eq!(after, before, "a refused tier writes nothing");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn create_refuses_a_cut_outside_the_write_root() {
        let (root, outside) = fixture_cut("outside");
        let allowed = root.join("allowed");
        fs::create_dir_all(&allowed).unwrap();
        let before = snapshot(&outside);
        let mut session = Session { automation_write_root: Some(allowed), ..Default::default() };
        let err = create_annotation(&mut session, &create_params(&outside, 100_000, 102_000)).unwrap_err().to_string();
        assert!(err.contains("write refused"), "{err}");
        assert_eq!(snapshot(&outside), before, "a refused write changes nothing");
        fs::remove_dir_all(&root).unwrap();
    }

    fn scratch_real_cut(root: &Path, name: &str) -> PathBuf {
        let cut = root.join(name);
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &cut);
        fs::create_dir_all(cut.join("audio/derived")).unwrap();
        fs::write(cut.join("audio/derived/hits.json"), b"{\"lang\":\"fr\",\"groups\":[]}").unwrap();
        cut
    }

    #[test]
    fn open_cut_refuses_a_plain_directory_and_a_cut_parent() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-open-cut-plain-{nanos}"));
        let cut = scratch_real_cut(&root, "real");
        let plain = root.join("plain");
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &plain);
        let mut session = Session { automation_write_root: None, ..Default::default() };
        let id = "ann_1795695302946_3863175b";
        for bad in [&plain, &root] {
            let err = session.execute("review.openCut", json!({"cutDir": bad.to_str().unwrap()})).unwrap_err().to_string();
            assert!(err.contains("cut"), "{err}");
        }
        let err = session.execute("review.setState", json!({"cutDir": plain.to_str().unwrap(), "id": id, "state": "validated"})).unwrap_err().to_string();
        assert!(err.contains("write refused"), "{err}");
        session.execute("review.openCut", json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        session.execute("review.setState", json!({"cutDir": cut.to_str().unwrap(), "id": id, "state": "validated"})).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn open_cut_never_widens_an_explicit_root() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-open-cut-root-{nanos}"));
        let allowed = scratch_real_cut(&root.join("allowed"), "cut");
        let outside = scratch_real_cut(&root.join("outside"), "cut");
        let mut session = Session { automation_write_root: Some(root.join("allowed")), ..Default::default() };
        let err = session.execute("review.openCut", json!({"cutDir": outside.to_str().unwrap()})).unwrap_err().to_string();
        assert!(err.contains("outside the automation write root"), "{err}");
        assert!(session.review_write_roots.is_empty(), "a refused open registers nothing");
        session.execute("review.openCut", json!({"cutDir": allowed.to_str().unwrap()})).unwrap();
        assert_eq!(session.review_write_roots.len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_seventeenth_opened_cut_replaces_the_oldest() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-open-cut-cap-{nanos}"));
        let mut session = Session { automation_write_root: None, ..Default::default() };
        let mut first = None;
        for n in 0..17 {
            let cut = scratch_real_cut(&root, &format!("cut-{n}"));
            if n == 0 {
                first = Some(cut.canonicalize().unwrap());
            }
            session.execute("review.openCut", json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        }
        assert_eq!(session.review_write_roots.len(), 16);
        assert!(!session.review_write_roots.contains(first.as_ref().unwrap()), "the oldest was evicted");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_opened_review_cut_is_writable_without_a_flag_but_its_neighbours_are_not() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-review-root-{nanos}"));
        let cut = scratch_real_cut(&root, "cut");
        let sibling = root.join("sibling");
        let neighbour = root.join("neighbour");
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04");
        copy_dir(&fixture, &sibling);
        copy_dir(&fixture, &neighbour);

        let mut session = Session { automation_write_root: None, ..Default::default() };
        let opened = session.execute("review.openCut", json!({"cutDir": cut.to_str().unwrap()})).unwrap();
        assert!(opened["cutDir"].as_str().is_some(), "openCut returns the canonical cut");

        let ann_path = cut.join("review/annotations.json");
        let before = fs::read(&ann_path).unwrap();
        let file: AnnotationsFile = serde_json::from_slice(&before).unwrap();
        let id = file.annotations[0].id.clone();
        session.execute("review.setState", json!({"cutDir": cut.to_str().unwrap(), "id": id, "state": "validated"})).unwrap();
        assert_ne!(fs::read(&ann_path).unwrap(), before, "the opened cut is writable with no flag");

        for other in [&sibling, &neighbour] {
            let err = session.execute("review.setState", json!({"cutDir": other.to_str().unwrap(), "id": id, "state": "validated"})).unwrap_err().to_string();
            assert!(err.contains("write refused"), "{err}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_refuses_an_unverified_restricted_vocabulary_unless_forced() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!("warncraft-export-unverified-{nanos}"));
        let cut = root.join("cut");
        copy_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04"), &cut);
        let derived = cut.join("audio/derived");
        fs::create_dir_all(&derived).unwrap();
        let hits = br#"{"lang":"fr","wordlist_file":"/nonexistent/warncraft-words.json","groups":[]}"#;
        fs::write(derived.join("hits.json"), hits).unwrap();
        let manifest = json!({
            "format": "pipeline.manifest/1",
            "stage": "audio.rebuild",
            "lang": "fr",
            "files": {"hits.json": {"sha256": "e986a81185dc33e5cf80c6287043af8add0ff150b5bf4cc9d1cedc0ac98346b8"}},
            "inputs": {"wordlist_sha256": "0000000000000000000000000000000000000000000000000000000000000000"}
        });
        fs::write(derived.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
        let ann_path = cut.join("review/annotations.json");
        let mut file: AnnotationsFile = serde_json::from_slice(&fs::read(&ann_path).unwrap()).unwrap();
        for a in &mut file.annotations {
            a.state = "validated".to_string();
        }
        fs::write(&ann_path, serde_json::to_vec(&file).unwrap()).unwrap();

        let mut session = Session { automation_write_root: Some(root.clone()), ..Default::default() };
        let params = json!({"cutDir": cut.to_str().unwrap()});
        let err = export_classification(&mut session, &params).unwrap_err().to_string();
        assert!(err.contains("restricted_vocabulary_unverified"), "{err}");
        assert!(err.contains("force"), "{err}");
        assert!(!cut.join("classification.json").exists(), "a refusal writes nothing");
        let mut forced = params.clone();
        forced["force"] = json!(true);
        export_classification(&mut session, &forced).unwrap();
        assert!(cut.join("classification.json").exists(), "force exports");
        fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(test)]
mod write_guard_tests {
    use super::write_dir;
    use crate::Session;
    use serde_json::json;

    #[test]
    fn a_write_path_under_test_vision_is_refused() {
        let session = Session::default();
        let params = json!({"cutDir": "/home/sero/Documents/test-vision/fr-stranger-things-s01e04-fr-stranger-things-s01e04"});
        let err = write_dir(&session, &params).unwrap_err().to_string();
        assert!(err.contains("outside the automation write root"), "{err}");
    }
}

fn issue_json(issues: &[afif_review::validate::Issue]) -> Vec<Value> {
    issues
        .iter()
        .map(|i| {
            json!({
                "severity": if i.severity == afif_review::validate::Severity::Error { "error" } else { "warning" },
                "code": i.code,
                "message": i.message,
                "annotationId": i.annotation_id,
            })
        })
        .collect()
}

fn export_include(p: &Value) -> afif_review::validate::IncludeUnvalidated {
    if p.get("includeUnvalidated").and_then(Value::as_bool) == Some(true) {
        afif_review::validate::IncludeUnvalidated::AsDraft
    } else {
        afif_review::validate::IncludeUnvalidated::No
    }
}

/// Preflight for `classification.json`: reads only, no file written.
pub(crate) fn validate_export(s: &mut Session, p: &Value) -> Result<Value> {
    let cut = write_dir(s, p)?;
    let store = AnnotationStore::load(&cut, now_ms()).map_err(|e| bad("review.validate", e.to_string()))?;
    let locale = afif_library::load_cut_detail(&cut).summary.language;
    let restricted = afif_library::restricted_checker(&cut);
    let issues = afif_review::validate::validate(store.file(), export_include(p), locale.as_deref(), &restricted);
    Ok(json!({"issues": issue_json(&issues)}))
}

/// Export `classification.json`. The only file written is `<cut>/classification.json`.
pub(crate) fn export_classification(s: &mut Session, p: &Value) -> Result<Value> {
    let cut = write_dir(s, p)?;
    let Some(locale) = afif_library::load_cut_detail(&cut).summary.language else {
        return Err(bad("review.exportClassification", "cannot determine the cut locale: no verified audio/derived/hits.json"));
    };
    let now = now_ms();
    let store = AnnotationStore::load(&cut, now).map_err(|e| bad("review.exportClassification", e.to_string()))?;
    let include = export_include(p);
    let restricted = afif_library::restricted_checker(&cut);
    let issues = afif_review::validate::validate(store.file(), include, Some(&locale), &restricted);
    let issue_values = issue_json(&issues);
    // Export must not fail open: an unverified vocabulary is only a warning in review.validate,
    // but this command needs a trustworthy word list unless the user explicitly forces it.
    let blocking: Vec<&Value> = issue_values.iter().filter(|i| i["severity"] == "error" || i["code"] == "restricted_vocabulary_unverified").collect();
    if !blocking.is_empty() && p.get("force").and_then(Value::as_bool) != Some(true) {
        let detail = blocking.iter().map(|i| format!("[{}] {}", i["code"], i["message"])).collect::<Vec<_>>().join("; ");
        return Err(bad(
            "review.exportClassification",
            format!("{detail}; rebuild the audio stage for this cut so the word-list digest is refreshed, or export with force:true"),
        ));
    }
    let out = afif_export::build(store.file(), include, &locale, now);
    let path = cut.join("classification.json");
    afif_export::write_atomic(&path, &out).map_err(|e| bad("review.exportClassification", e))?;
    Ok(json!({"path": path.to_string_lossy(), "exported": out.events.len(), "issues": issue_values}))
}
