//! Apply edits and cuts (Step 6): the profile-driven skip/mute/patch plan, and its live playback.
//!
//! The model is Warnwatch's, ported: a **profile** (`warnwatch.profile/1`, a user preference kept
//! in the data dir, not in the cut) says per topic or category prefix what to do — `skip`, `mute`,
//! `patch` (accepted AI edit; without one the span is left in place — patching never cuts on
//! its own), `blur` (rendered as a cut until there is a bbox), or
//! `none` — gated by rule (`ignore` / `warn` from a severity / `always`). [`build_plan`] turns a
//! cut's annotations and accepted edits into the effective plan: cuts are the merged union and
//! beat everything inside them; mutes and patches survive only outside the cuts. That plan is the
//! one source of truth the Review panel shows and playback applies: skips jump, mutes silence.
//! Patch ranges are reported but not played specially — a patch applied in the timeline (Step 5)
//! is a real clip and plays as one.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use afif_model::annotations::AnnotationsFile;
use afif_model::edits::EditsFile;
use filmcraft_edit::{EditCtx, split_track_at, transcript::ripple_delete_ranges};
use filmcraft_project::{ItemId, Project, Sequence};
use filmcraft_time::{TICKS_PER_SECOND, Tick, TimeRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::bad;
use crate::review::cut_dir;
use crate::{Result, Session};

/// The `format` value of a profile file.
pub const PROFILE_FORMAT: &str = "warnwatch.profile/1";

/// Annotation states the plan acts on (Warnwatch's approved set for rendering): a draft the
/// reviewer has not decided counts, because the point of the preview is to judge it.
pub const APPROVED_STATES: [&str; 3] = ["draft", "validated", "disputed"];

const RULES: [&str; 3] = ["ignore", "warn", "always"];
const ACTIONS: [&str; 5] = ["skip", "mute", "blur", "none", "patch"];

/// One profile line: a topic slug or a category prefix (`language.`), when it applies, and what
/// happens then.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileRule {
    pub topic: String,
    /// `"ignore" | "warn" | "always"`.
    pub rule: String,
    /// Lowest severity (tier) a `warn` rule applies from, 1–4.
    pub min_severity: u8,
    /// `"skip" | "mute" | "blur" | "none" | "patch"`.
    pub action: String,
}

impl ProfileRule {
    pub fn new(topic: &str, rule: &str, min_severity: u8, action: &str) -> Self {
        Self { topic: topic.to_string(), rule: rule.to_string(), min_severity, action: action.to_string() }
    }

    /// A rule matches a topic slug exactly, or every topic of a category prefix (trailing dot).
    #[must_use]
    pub fn matches(&self, slug: &str) -> bool {
        if self.topic.ends_with('.') { slug.starts_with(&self.topic) } else { slug == self.topic }
    }
}

/// The player profile: the user's own preference, kept in the app data dir (`review-profile.json`),
/// never in a cut. The built-in default is Warnwatch's starting profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub format: String,
    pub name: String,
    pub rules: Vec<ProfileRule>,
}

impl Default for Profile {
    fn default() -> Self {
        let rule = ProfileRule::new;
        Self {
            format: PROFILE_FORMAT.to_string(),
            name: "custom".to_string(),
            rules: vec![
                rule("language.slurs_hate", "always", 4, "skip"),
                rule("language.profanity", "warn", 2, "mute"),
                rule("language.blasphemy", "warn", 2, "mute"),
                rule("language.crude_humor", "warn", 2, "mute"),
                rule("sex.kissing_romance", "warn", 2, "skip"),
                rule("sex.nudity", "always", 4, "skip"),
                rule("sex.revealing_attire", "warn", 3, "skip"),
                rule("violence.fighting", "warn", 3, "skip"),
                rule("violence.armed_combat", "always", 4, "skip"),
                rule("violence.blood_gore", "always", 4, "skip"),
                rule("scary.horror_imagery", "warn", 3, "skip"),
                rule("substances.alcohol", "warn", 2, "mute"),
                rule("substances.smoking_vaping", "warn", 2, "mute"),
            ],
        }
    }
}

/// The action a profile asks for on a topic at a tier: `"skip" | "mute" | "patch" | "none"`.
/// An exact-topic rule beats a category prefix; among equally specific rules the later wins, so
/// re-adding a rule overrides it. `blur` has no bbox yet and falls back to a cut.
#[must_use]
pub fn action_for(profile: &Profile, slug: &str, tier: u8) -> &'static str {
    let mut best: Option<&ProfileRule> = None;
    for r in &profile.rules {
        if !r.matches(slug) {
            continue;
        }
        match best {
            Some(b) if b.topic.len() > r.topic.len() => {}
            _ => best = Some(r),
        }
    }
    let Some(r) = best else { return "none" };
    let applies = match r.rule.as_str() {
        "ignore" => false,
        "warn" => tier >= r.min_severity,
        "always" => true,
        _ => false,
    };
    if !applies {
        return "none";
    }
    match r.action.as_str() {
        "skip" => "skip",
        "mute" => "mute",
        "patch" => "patch",
        "blur" => "skip",
        _ => "none",
    }
}

fn validate_profile(profile: &Profile, cmd: &str) -> Result<()> {
    for rule in &profile.rules {
        if rule.topic.trim().is_empty() {
            return Err(bad(cmd, "a profile rule needs a topic"));
        }
        if !RULES.contains(&rule.rule.as_str()) {
            return Err(bad(cmd, format!("rule {:?} must be one of {}", rule.rule, RULES.join(", "))));
        }
        if !ACTIONS.contains(&rule.action.as_str()) {
            return Err(bad(cmd, format!("action {:?} must be one of {}", rule.action, ACTIONS.join(", "))));
        }
        if !(1..=4).contains(&rule.min_severity) {
            return Err(bad(cmd, format!("min_severity {} must be 1-4", rule.min_severity)));
        }
    }
    Ok(())
}

/// Load the persisted profile; a missing or unreadable file yields the built-in default.
#[must_use]
pub fn load_profile_file(path: &Path) -> Profile {
    std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The applied plan while playback applies edits: merged cut and mute ranges in sequence ticks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppliedPlan {
    pub skips: Vec<(Tick, Tick)>,
    pub mutes: Vec<(Tick, Tick)>,
}

impl AppliedPlan {
    /// The skip range containing `t` jumps to its end (forward playback).
    #[must_use]
    pub fn skip_to(&self, t: Tick) -> Option<Tick> {
        self.skips.iter().find(|(s, e)| t >= *s && t < *e).map(|(_, e)| *e)
    }
}

struct PlanEdit {
    annotation_id: Option<String>,
    topic: String,
    tier: u8,
    action: String,
    start_ms: i64,
    end_ms: i64,
    edit_id: Option<String>,
    fallback: Option<String>,
}

fn merge_ranges(mut ranges: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    ranges.retain(|(s, e)| *e > *s);
    for r in &mut ranges {
        r.0 = r.0.max(0);
    }
    ranges.sort();
    let mut out: Vec<(i64, i64)> = Vec::new();
    for (s, e) in ranges {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

fn subtract_cuts(range: (i64, i64), cuts: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let (mut s, e) = range;
    let mut out = Vec::new();
    if e <= s {
        return out;
    }
    for (cs, ce) in cuts {
        if *ce <= s {
            continue;
        }
        if *cs >= e {
            break;
        }
        if *cs > s {
            out.push((s, (*cs).min(e)));
        }
        if *ce > s {
            s = *ce;
        }
        if s >= e {
            break;
        }
    }
    if s < e {
        out.push((s, e));
    }
    out
}

/// The annotations the profile acts on, as skip/mute/patch edits. A `patch` action uses the
/// annotation's accepted AI edit (over the edit's own span); without one it stays a patch over
/// the annotation's span — listed, never cut — saying so. One edit serving several annotations
/// produces one patch.
fn approved_edits(cut: &Path, profile: &Profile) -> Result<Vec<PlanEdit>> {
    const CMD: &str = "review.applyPlan";
    let ann_path = cut.join("review/annotations.json");
    // A freshly processed cut has no annotations.json until the first annotation is made; that
    // is an empty plan, not an error (the annotation store loads the same way).
    let file: AnnotationsFile = match std::fs::read(&ann_path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| bad(CMD, format!("{}: {e}", ann_path.display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AnnotationsFile::empty(&cut.to_string_lossy(), 0),
        Err(e) => return Err(bad(CMD, format!("{}: {e}", ann_path.display()))),
    };
    let edits_path = cut.join("review/edits.json");
    let edits: EditsFile = match std::fs::read(&edits_path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| bad(CMD, format!("{}: {e}", edits_path.display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => EditsFile::empty(0),
        Err(e) => return Err(bad(CMD, format!("{}: {e}", edits_path.display()))),
    };
    let mut out: Vec<PlanEdit> = Vec::new();
    let mut patched: HashSet<String> = HashSet::new();
    for a in &file.annotations {
        if a.global || !APPROVED_STATES.contains(&a.state.as_str()) {
            continue;
        }
        let action = action_for(profile, &a.topic.slug, a.topic.tier);
        let (s, e) = (a.span_ms[0], a.span_ms[1]);
        if action == "none" || e <= s {
            continue;
        }
        if action == "patch" {
            let accepted = edits.edits.iter().find(|ed| {
                (ed.annotation_id == a.id || ed.linked_annotation_ids.iter().any(|id| id == &a.id)) && ed.state == "accepted" && ed.result_run.is_some()
            });
            match accepted {
                Some(ed) if patched.insert(ed.id.clone()) => out.push(PlanEdit {
                    annotation_id: Some(a.id.clone()),
                    topic: a.topic.slug.clone(),
                    tier: a.topic.tier,
                    action: "patch".to_string(),
                    start_ms: ed.span_ms[0],
                    end_ms: ed.span_ms[1],
                    edit_id: Some(ed.id.clone()),
                    fallback: None,
                }),
                Some(_) => {}
                None => out.push(PlanEdit {
                    annotation_id: Some(a.id.clone()),
                    topic: a.topic.slug.clone(),
                    tier: a.topic.tier,
                    action: "patch".to_string(),
                    start_ms: s,
                    end_ms: e,
                    edit_id: None,
                    fallback: Some("no accepted AI edit → left in place (patch does not cut)".to_string()),
                }),
            }
            continue;
        }
        out.push(PlanEdit {
            annotation_id: Some(a.id.clone()),
            topic: a.topic.slug.clone(),
            tier: a.topic.tier,
            action: action.to_string(),
            start_ms: s,
            end_ms: e,
            edit_id: None,
            fallback: None,
        });
    }
    out.sort_by_key(|e| (e.start_ms, e.end_ms));
    Ok(out)
}

/// Build the effective plan JSON for a cut under `profile`: merged cuts, mutes outside the cuts,
/// patches outside the cuts, union totals, and one note per edit.
pub fn build_plan(cut: &Path, profile: &Profile) -> Result<Value> {
    let edits = approved_edits(cut, profile)?;
    let skips = merge_ranges(edits.iter().filter(|e| e.action == "skip").map(|e| (e.start_ms, e.end_ms)).collect());
    let mut mute_ranges = Vec::new();
    for e in edits.iter().filter(|e| e.action == "mute") {
        mute_ranges.extend(subtract_cuts((e.start_ms, e.end_ms), &skips));
    }
    let mutes = merge_ranges(mute_ranges);
    let mut patches: Vec<Value> = Vec::new();
    for e in edits.iter().filter(|e| e.action == "patch") {
        for (s, t) in subtract_cuts((e.start_ms, e.end_ms), &skips) {
            patches.push(json!({"editId": e.edit_id, "annotationId": e.annotation_id, "startMs": s, "endMs": t}));
        }
    }
    let union_ms = |ranges: &[(i64, i64)]| ranges.iter().map(|(s, e)| e - s).sum::<i64>();
    let patched_ms = union_ms(&merge_ranges(patches.iter().map(|p| (p["startMs"].as_i64().unwrap_or(0), p["endMs"].as_i64().unwrap_or(0))).collect()));
    let notes: Vec<Value> = edits
        .iter()
        .map(|e| {
            let total = (e.end_ms - e.start_ms).max(0);
            let mut covered: i64 = 0;
            let mut by: Vec<String> = Vec::new();
            for o in edits.iter().filter(|o| o.action == "skip") {
                if o.annotation_id.is_some() && o.annotation_id == e.annotation_id {
                    continue;
                }
                let s = o.start_ms.max(e.start_ms);
                let t = o.end_ms.min(e.end_ms);
                if t > s {
                    covered += t - s;
                    if let Some(id) = &o.annotation_id {
                        by.push(id.clone());
                    }
                }
            }
            let covered = covered.min(total);
            let absorbed = if total <= 0 || covered <= 0 {
                "none"
            } else if covered >= total {
                "fully"
            } else {
                "partly"
            };
            json!({"annotationId": e.annotation_id, "topic": e.topic, "action": e.action, "absorbed": absorbed, "by": by})
        })
        .collect();
    Ok(json!({
        "skips": skips,
        "mutes": mutes,
        "patches": patches,
        "removedMs": union_ms(&skips),
        "mutedMs": union_ms(&mutes),
        "patchedMs": patched_ms,
        "edits": edits.iter().map(|e| json!({
            "annotationId": e.annotation_id, "topic": e.topic, "tier": e.tier, "action": e.action,
            "startMs": e.start_ms, "endMs": e.end_ms, "editId": e.edit_id, "fallback": e.fallback,
        })).collect::<Vec<_>>(),
        "notes": notes,
    }))
}

pub(crate) fn profile_query(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({"profile": s.review_profile}))
}

pub(crate) fn profile_set(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.profileSet";
    let value = p.get("profile").ok_or_else(|| bad(CMD, "need profile {name, rules:[{topic, rule, min_severity, action}]}"))?;
    let mut profile: Profile = serde_json::from_value(value.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    profile.format = PROFILE_FORMAT.to_string();
    validate_profile(&profile, CMD)?;
    s.review_profile = profile.clone();
    // The stored ranges were resolved under the old profile; drop them rather than apply stale ones.
    let cleared = s.review_apply.take().is_some();
    if let Some(path) = &s.profile_path {
        let bytes = serde_json::to_vec_pretty(&profile).map_err(|e| bad(CMD, e.to_string()))?;
        s.services.write_file(&path.to_string_lossy(), &bytes).map_err(|e| bad(CMD, format!("{}: {e}", path.display())))?;
    }
    Ok(json!({"profile": profile, "applyCleared": cleared}))
}

pub(crate) fn apply_plan_query(s: &mut Session, p: &Value) -> Result<Value> {
    let cut = cut_dir(p)?;
    build_plan(&cut, &s.review_profile)
}

/// Turn apply on (store the plan's ranges in sequence ticks) or off (clear them).
pub(crate) fn set_apply(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.setApply";
    let on = p.get("on").and_then(Value::as_bool).ok_or_else(|| bad(CMD, "need on (bool)"))?;
    if !on {
        s.review_apply = None;
        return Ok(json!({"on": false}));
    }
    let cut = cut_dir(p)?;
    let plan = build_plan(&cut, &s.review_profile)?;
    let Some(seq) = s.active_sequence() else {
        return Err(bad(CMD, "open the cut's sequence first: the plan plays on its timeline"));
    };
    let (skips, mutes) = plan_ticks(seq, &plan, CMD)?;
    s.review_apply = Some(AppliedPlan { skips, mutes });
    Ok(json!({"on": true, "plan": plan}))
}

/// The plan's skip/mute millisecond ranges as `seq` ticks: whole frames, clamped to the
/// sequence's length, at the sequence's own frame rate.
fn plan_ticks(seq: &Sequence, plan: &Value, cmd: &str) -> Result<(Vec<(Tick, Tick)>, Vec<(Tick, Tick)>)> {
    let rate = seq.settings.frame_rate;
    let fps = afif_time::Fps::new(u32::try_from(rate.num).unwrap_or(0), u32::try_from(rate.den).unwrap_or(0))
        .ok_or_else(|| bad(cmd, "the sequence has no valid frame rate"))?;
    let total_frames = rate.frame_at(seq.duration());
    let convert = |key: &str| -> Vec<(Tick, Tick)> {
        plan[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|range| {
                        let pair = range.as_array()?;
                        let start = fps.ms_to_frame(pair.first()?.as_i64()?).clamp(0, total_frames);
                        let end = fps.ms_to_frame(pair.get(1)?.as_i64()?).clamp(start, total_frames);
                        (end > start).then_some((rate.tick_of(start), rate.tick_of(end)))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    Ok((convert("skips"), convert("mutes")))
}

fn tick_ms(t: Tick) -> i64 {
    i64::try_from(i128::from(t.0) * 1_000 / i128::from(TICKS_PER_SECOND)).unwrap_or(i64::MAX)
}

fn overlap_duration(ranges: &[(Tick, Tick)], range: TimeRange) -> Tick {
    let mut d = Tick::ZERO;
    for &(s, e) in ranges {
        let (a, b) = (s.max(range.start), e.min(range.end()));
        if b > a {
            d += b - a;
        }
    }
    d
}

/// An export baked with the applied plan: the throwaway project to render instead of the
/// session's, the export range in that project's ticks, and the plan totals (milliseconds)
/// that fell inside the original range.
pub(crate) struct BakedExport {
    pub project: Arc<Project>,
    pub range: TimeRange,
    pub removed_ms: i64,
    pub muted_ms: i64,
}

/// Bake `plan` (a [`build_plan`] result) into a clone of `project` for exporting `seq` over
/// `range`: skips are ripple-deleted, mutes disable the audio clips they cover. The session's
/// project is never touched and no undo step is made — the clone goes only to the exporter, so
/// every format (video, audio-only, image sequences) renders the edited timeline as-is, and a
/// `patch` action's accepted edit, already a clip in the timeline, renders like any other clip.
/// `None` when the plan acts on nothing in `seq`; an error when the edits remove the whole range.
pub(crate) fn bake_plan(s: &Session, project: &Arc<Project>, seq_id: ItemId, range: TimeRange, plan: &Value, cmd: &str) -> Result<Option<BakedExport>> {
    let (rate, skips, mutes) = {
        let q = project.sequence(seq_id).ok_or_else(|| bad(cmd, "no such sequence"))?;
        let (skips, mutes) = plan_ticks(q, plan, cmd)?;
        (q.settings.frame_rate, skips, mutes)
    };
    if skips.is_empty() && mutes.is_empty() {
        return Ok(None);
    }
    let removed_ms = tick_ms(overlap_duration(&skips, range));
    let muted_ms = tick_ms(overlap_duration(&mutes, range));
    // A source tick with the skips before it removed: where material lands in the baked timeline.
    let map = |t: Tick| {
        let mut d = Tick::ZERO;
        for &(a, b) in &skips {
            let (x, y) = (a.max(Tick::ZERO), b.min(t));
            if y > x {
                d += y - x;
            }
        }
        t - d
    };
    let mapped_range = TimeRange::from_bounds(map(range.start), map(range.end()));
    if mapped_range.duration <= Tick::ZERO {
        return Err(bad(cmd, "the applied edits remove the whole export range: nothing is left to export"));
    }
    let mapped_mutes: Vec<(Tick, Tick)> = mutes
        .iter()
        .filter_map(|&(a, b)| {
            let (x, y) = (map(a), map(b));
            (y > x).then_some((x, y))
        })
        .collect();

    let mut baked = project.clone();
    {
        let proj = Arc::make_mut(&mut baked);
        let snapshot = project.clone();
        let media = s.media.clone();
        let durations = move |id: ItemId| crate::media_duration(&snapshot, &media, id);
        let starts_snapshot = project.clone();
        let starts = move |id: ItemId| crate::media_start(&starts_snapshot, id);
        let mut next_id = proj.next_id;
        let q = proj.sequence_mut(seq_id).ok_or_else(|| bad(cmd, "no such sequence"))?;
        // Export-only clone: locked tracks and unlocked caption tracks must not keep skipped
        // material the ripple delete would otherwise leave in the file.
        for tr in q.all_tracks_mut() {
            tr.locked = false;
        }
        for ct in &mut q.caption_tracks {
            ct.locked = false;
            ct.sync_lock = true;
        }
        let mut ctx = EditCtx { next_id: &mut next_id, media_duration: &durations, media_start: &starts, min_duration: rate.frame_duration() };
        if !skips.is_empty() {
            let ranges: Vec<TimeRange> = skips.iter().map(|&(a, b)| TimeRange::from_bounds(a, b)).collect();
            ripple_delete_ranges(q, ranges, &mut ctx);
        }
        if !mapped_mutes.is_empty() {
            let mut bounds: Vec<Tick> = mapped_mutes.iter().flat_map(|&(a, b)| [a, b]).collect();
            bounds.sort();
            bounds.dedup();
            let mut links = HashMap::new();
            for tr in &mut q.audio_tracks {
                for &b in &bounds {
                    split_track_at(tr, b, &mut ctx, &mut links);
                }
                for item in &mut tr.items {
                    if mapped_mutes.iter().any(|&(a, b)| item.start >= a && item.end() <= b) {
                        item.enabled = false;
                    }
                }
            }
        }
        q.check().map_err(|e| bad(cmd, format!("the applied edits do not form a valid timeline: {e}")))?;
        proj.next_id = next_id;
    }
    Ok(Some(BakedExport { project: baked, range: mapped_range, removed_ms, muted_ms }))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::json;

    use super::{Profile, ProfileRule, action_for, build_plan, load_profile_file, profile_set};
    use crate::Session;

    fn rule(topic: &str, action: &str, sev: u8, kind: &str) -> ProfileRule {
        ProfileRule::new(topic, kind, sev, action)
    }

    #[test]
    fn profile_precedence_severity_and_blur_fallback() {
        let p = Profile::default();
        assert_eq!(action_for(&p, "language.profanity", 1), "none", "warn starts at tier 2");
        assert_eq!(action_for(&p, "language.profanity", 2), "mute");
        assert_eq!(action_for(&p, "language.slurs_hate", 1), "skip", "always ignores severity");
        assert_eq!(action_for(&p, "themes.war_terror", 4), "none", "no rule, no action");
        let blur = Profile { rules: vec![rule("sex.nudity", "blur", 1, "always")], ..Profile::default() };
        assert_eq!(action_for(&blur, "sex.nudity", 1), "skip", "blur cuts until there is a bbox");
        let layered = Profile { rules: vec![rule("language.", "mute", 1, "always"), rule("language.profanity", "skip", 1, "always")], ..Profile::default() };
        assert_eq!(action_for(&layered, "language.profanity", 1), "skip", "exact beats prefix");
        assert_eq!(action_for(&layered, "language.blasphemy", 1), "mute", "prefix still applies");
        let overridden =
            Profile { rules: vec![rule("language.profanity", "mute", 1, "always"), rule("language.profanity", "none", 1, "ignore")], ..Profile::default() };
        assert_eq!(action_for(&overridden, "language.profanity", 4), "none", "the later rule wins");
    }

    fn ann(id: &str, slug: &str, tier: u8, state: &str, span: [i64; 2]) -> serde_json::Value {
        json!({"id": id, "cut": "cut", "span_ms": span, "topic": {"slug": slug, "tier": tier},
               "state": state, "created_ms": 1, "updated_ms": 1})
    }

    fn write_cut(tag: &str, annotations: Vec<serde_json::Value>, edits: serde_json::Value) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!("warncraft-apply-{tag}-{nanos}"));
        let cut = root.join("cut");
        std::fs::create_dir_all(cut.join("review")).unwrap();
        let file = json!({"format": "warnwatch.annotations/1", "cut": "cut", "annotations": annotations, "updated_ms": 1});
        std::fs::write(cut.join("review/annotations.json"), serde_json::to_string_pretty(&file).unwrap()).unwrap();
        std::fs::write(cut.join("review/edits.json"), serde_json::to_string_pretty(&edits).unwrap()).unwrap();
        cut
    }

    fn cleanup(cut: &Path) {
        let _ = std::fs::remove_dir_all(cut.parent().unwrap());
    }

    #[test]
    fn plan_resolves_cuts_mutes_patches_and_fallbacks() {
        let annotations = vec![
            ann("a1", "language.profanity", 2, "validated", [1_000, 2_000]),
            ann("a2", "language.profanity", 1, "validated", [3_000, 4_000]),
            ann("a3", "language.slurs_hate", 4, "disputed", [1_500, 2_500]),
            ann("a4", "violence.fighting", 3, "draft", [10_000, 12_000]),
            ann("a5", "sex.nudity", 4, "validated", [11_000, 13_000]),
            ann("a6", "sex.nudity", 4, "validated", [20_000, 21_000]),
            ann("a7", "language.profanity", 4, "validated", [30_000, 31_000]),
        ];
        // a7 is global: the plan never acts on it.
        let mut annotations = annotations;
        annotations[6]["global"] = json!(true);
        let edits = json!({"format": "warnwatch.edits/1", "edits": [{
            "id": "edt_1", "annotation_id": "a5", "operation": "remove", "span_ms": [10_500, 13_500],
            "state": "accepted", "result_run": "run_1", "created_ms": 1, "updated_ms": 1,
        }], "updated_ms": 1});
        let cut = write_cut("plan", annotations, edits);
        let mut profile = Profile::default();
        profile.rules.push(rule("sex.nudity", "patch", 1, "always"));

        let plan = build_plan(&cut, &profile).unwrap();
        // a2 below severity, a7 global: neither acts.
        let acted: Vec<&str> = plan["edits"].as_array().unwrap().iter().filter_map(|e| e["annotationId"].as_str()).collect();
        assert_eq!(acted, ["a1", "a3", "a4", "a5", "a6"], "{acted:?}");
        // Cuts: a3 [1500,2500] and a4 [10000,12000]. a6's patch has no accepted edit, so it
        // is listed as a patch and never cut: it appears in neither skips nor mutes.
        assert_eq!(plan["skips"], json!([[1500, 2500], [10000, 12000]]));
        // The profanity mute loses its second half to the slur cut.
        assert_eq!(plan["mutes"], json!([[1000, 1500]]));
        assert_eq!(plan["removedMs"], 1000 + 2000);
        assert_eq!(plan["mutedMs"], 500);
        // The accepted edit patches over its own (wider) span, minus a4's cut inside it;
        // a6's patch waits (editId null) over its annotation span.
        assert_eq!(
            plan["patches"],
            json!([
                {"editId": "edt_1", "annotationId": "a5", "startMs": 12000, "endMs": 13500},
                {"editId": null, "annotationId": "a6", "startMs": 20000, "endMs": 21000},
            ])
        );
        assert_eq!(plan["patchedMs"], 1500 + 1000);
        // a6 has no accepted edit: left in place as a patch, with the fallback said out loud.
        let a6 = plan["edits"].as_array().unwrap().iter().find(|e| e["annotationId"] == "a6").unwrap();
        assert_eq!(a6["action"], "patch");
        assert_eq!(a6["fallback"], "no accepted AI edit → left in place (patch does not cut)");
        // a1's mute is partly swallowed by a3's cut.
        let note = plan["notes"].as_array().unwrap().iter().find(|n| n["annotationId"] == "a1").unwrap();
        assert_eq!(note["absorbed"], "partly");
        assert_eq!(note["by"], json!(["a3"]));
        cleanup(&cut);
    }

    #[test]
    fn a_cut_without_annotations_file_plans_empty() {
        // A freshly processed cut: review/ exists (the preview step made it) but no annotation
        // has been made yet, so annotations.json was never written. That is an empty plan.
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!("warncraft-apply-fresh-{nanos}"));
        let cut = root.join("cut");
        std::fs::create_dir_all(cut.join("review")).unwrap();
        let plan = build_plan(&cut, &Profile::default()).unwrap();
        assert_eq!(plan["edits"], json!([]));
        assert_eq!(plan["skips"], json!([]));
        assert_eq!(plan["removedMs"], 0);
        cleanup(&cut);
    }

    #[test]
    fn set_apply_stores_tick_ranges_and_profile_set_persists() {
        use std::sync::Arc;

        use filmcraft_media::{DemoScene, Generator, generators::GeneratorSource};
        use filmcraft_project::Label;
        use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick};

        let annotations =
            vec![ann("a1", "language.profanity", 2, "validated", [1_000, 2_000]), ann("a3", "language.slurs_hate", 4, "validated", [3_000, 4_000])];
        let cut = write_cut("apply", annotations, json!({"format": "warnwatch.edits/1", "edits": [], "updated_ms": 1}));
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

        s.execute("review.setApply", json!({"cutDir": cut.to_str().unwrap(), "on": true})).unwrap();
        let applied = s.review_apply.clone().expect("the plan is stored");
        let fps = afif_time::Fps::new(24, 1).unwrap();
        let want = |ms: i64| FrameRate::FPS_24.tick_of(fps.ms_to_frame(ms));
        assert_eq!(applied.skips, vec![(want(3_000), want(4_000))]);
        assert_eq!(applied.mutes, vec![(want(1_000), want(2_000))]);
        assert_eq!(applied.skip_to(want(3_500)), Some(want(4_000)));
        assert_eq!(applied.skip_to(want(2_500)), None);

        // profileSet validates, persists, and clears the stored plan.
        let path = cut.parent().unwrap().join("review-profile.json");
        s.profile_path = Some(path.clone());
        let mut profile = Profile::default();
        profile.rules.push(rule("language.profanity", "skip", 1, "always"));
        profile_set(&mut s, &json!({"profile": profile})).unwrap();
        assert!(path.is_file(), "the profile was persisted");
        assert_eq!(load_profile_file(&path).rules.len(), Profile::default().rules.len() + 1);
        assert!(s.review_apply.is_none(), "stale ranges are dropped");
        for bad in [
            json!({"profile": {"name": "x", "rules": [{"topic": "language.profanity", "rule": "warn", "min_severity": 2, "action": "explode"}]}}),
            json!({"profile": {"name": "x", "rules": [{"topic": "language.profanity", "rule": "warn", "min_severity": 9, "action": "mute"}]}}),
            json!({"profile": {"name": "x", "rules": [{"topic": "", "rule": "warn", "min_severity": 1, "action": "mute"}]}}),
        ] {
            assert!(profile_set(&mut s, &bad).is_err(), "{bad}");
        }
        cleanup(&cut);
    }
}
