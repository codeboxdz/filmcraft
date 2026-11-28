//! Hit groups (`hits.json`, `visual_hits.json`) with restricted text masked at the source.
//!
//! The types that leave this crate have no field that can hold a matched word or a subtitle cue:
//! the parser never reads `located[].word` or `cue_hits[]`. The one text field, [`HitGroup::text`]
//! (the transcript line each ASR run heard), is replaced by [`MASK`] for a restricted group, and a
//! group counts as restricted when the file says so or when its category or an entry id names a
//! slur (over-masking is the safe direction).
//!
//! An item that does not parse is skipped and counted in [`HitsLayer::skipped`]; one bad group never
//! hides the rest.

use std::collections::BTreeMap;

use afif_time::Ms;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::util::{bool_of, clip, count_of, secs_to_ms, str_list, str_of, tier_of};

/// What replaces the text of a restricted group. Same wording as Warnwatch.
pub const MASK: &str = "••• restricted •••";

/// More groups than this in one file are counted as skipped.
const MAX_GROUPS: usize = 200_000;

/// At most this many located word spans are kept per group.
const MAX_LOCATED: usize = 1000;

/// Where Whisper found a word: a time span and a probability, never the word itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocatedSpan {
    /// The word-list entry id (`en.prof.hell`).
    pub entry: Option<String>,
    pub start_ms: Ms,
    pub end_ms: Ms,
    pub prob: Option<f64>,
}

/// One occurrence layer entry. Times are milliseconds on the cut's timeline.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HitGroup {
    /// Carry-over id (`hit_…`, `vhit_…`); evidence refs key on it.
    pub id: Option<String>,
    pub category: Option<String>,
    pub start_ms: Option<Ms>,
    pub end_ms: Option<Ms>,
    pub seg_start_ms: Option<Ms>,
    pub seg_end_ms: Option<Ms>,
    /// 1 to 4; anything else in the file becomes `None`.
    pub tier: Option<u8>,
    pub count: Option<u32>,
    /// `"3/4"`: how many ASR runs agree.
    pub agree: Option<String>,
    pub found_by: Vec<String>,
    /// `word`, `cue` or `segment`. A `segment` span is not safe to mute.
    pub timing: Option<String>,
    pub timing_untrusted: bool,
    pub flags: Vec<String>,
    /// `confirmed`, `accepted`, `review`, `suspect`, `subtitle_only`.
    pub status: Option<String>,
    pub status_basis: Option<String>,
    pub restricted: bool,
    /// Word-list entry ids (`fr.prof.merde`).
    pub entries: Vec<String>,
    /// Transcript line per ASR run; every value is [`MASK`] when `restricted`.
    pub text: BTreeMap<String, String>,
    pub locate: Option<String>,
    pub located: Vec<LocatedSpan>,
    pub sub_state: Option<String>,
    pub review: Option<String>,
    /// Visual branch only: the detector score and the raw label.
    pub score: Option<f64>,
    pub label: Option<String>,
}

/// A parsed hits file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HitsLayer {
    pub lang: Option<String>,
    /// The word-list stamp (`seed-from-…:hash`).
    pub wordlist: Option<String>,
    /// The word-list path the file was built from (used for the stale check).
    pub wordlist_file: Option<String>,
    /// A short stamp of the registered subtitle (`file:hash10`), when there is one.
    pub subtitle: Option<String>,
    pub taxonomy_version: Option<String>,
    pub rubric_version: Option<String>,
    /// The vision model (visual hits only).
    pub model: Option<String>,
    pub groups: Vec<HitGroup>,
    /// Items that were not objects, or beyond the cap.
    pub skipped: usize,
}

fn names_a_slur(s: &str) -> bool {
    s.to_ascii_lowercase().contains("slur")
}

fn is_restricted(o: &Map<String, Value>, category: Option<&str>, entries: &[String]) -> bool {
    bool_of(o, "restricted") || category.is_some_and(names_a_slur) || entries.iter().any(|e| e.split('.').nth(1).is_some_and(names_a_slur))
}

fn span(o: &Map<String, Value>, key: &str) -> Option<Ms> {
    o.get(key).and_then(Value::as_f64).and_then(secs_to_ms)
}

fn located(o: &Map<String, Value>) -> Vec<LocatedSpan> {
    o.get("located")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .take(MAX_LOCATED)
                .filter_map(|item| {
                    let m = item.as_object()?;
                    let (start_ms, end_ms) = (span(m, "start")?, span(m, "end")?);
                    (end_ms >= start_ms).then(|| LocatedSpan {
                        entry: str_of(m, "entry"),
                        start_ms,
                        end_ms,
                        prob: m.get("prob").and_then(Value::as_f64).filter(|p| p.is_finite()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn text_lines(o: &Map<String, Value>, restricted: bool) -> BTreeMap<String, String> {
    o.get("text")
        .and_then(Value::as_object)
        .map(|m| m.iter().take(64).filter_map(|(run, v)| v.as_str().map(|t| (clip(run), if restricted { MASK.to_string() } else { clip(t) }))).collect())
        .unwrap_or_default()
}

fn group_from(v: &Value) -> Option<HitGroup> {
    let o = v.as_object()?;
    let category = str_of(o, "category");
    let entries = str_list(o, "entries");
    let restricted = is_restricted(o, category.as_deref(), &entries);
    Some(HitGroup {
        id: str_of(o, "id"),
        start_ms: span(o, "start"),
        end_ms: span(o, "end"),
        seg_start_ms: span(o, "seg_start"),
        seg_end_ms: span(o, "seg_end"),
        tier: tier_of(o, "tier"),
        count: count_of(o, "count"),
        agree: str_of(o, "agree"),
        found_by: str_list(o, "found_by"),
        timing: str_of(o, "timing"),
        timing_untrusted: bool_of(o, "timing_untrusted"),
        flags: str_list(o, "flags"),
        status: str_of(o, "status"),
        status_basis: str_of(o, "status_basis"),
        restricted,
        text: text_lines(o, restricted),
        locate: str_of(o, "locate"),
        located: located(o),
        sub_state: str_of(o, "sub_state"),
        review: str_of(o, "review"),
        score: o.get("score").and_then(Value::as_f64).filter(|s| s.is_finite()),
        label: str_of(o, "label"),
        category,
        entries,
    })
}

/// `"file:hash10"` for an object, the string itself for a string (older files), `None` otherwise.
fn subtitle_stamp(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(clip(s)),
        Value::Object(o) => {
            let file = o.get("file").and_then(Value::as_str).unwrap_or("subtitle");
            let hash: String = o.get("sha256").and_then(Value::as_str).unwrap_or_default().chars().take(10).collect();
            Some(clip(&format!("{file}:{hash}")))
        }
        _ => None,
    }
}

/// Parses `hits.json` or `visual_hits.json` bytes (already verified by the gate).
///
/// # Errors
/// A sentence when the bytes are not a JSON object.
pub(crate) fn parse_hits(bytes: &[u8]) -> Result<HitsLayer, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("hit groups unreadable ({e})"))?;
    let o = v.as_object().ok_or_else(|| "hit groups file is not a JSON object".to_string())?;
    let items: &[Value] = match o.get("groups").and_then(Value::as_array) {
        Some(a) => a.as_slice(),
        None => &[],
    };
    let groups: Vec<HitGroup> = items.iter().take(MAX_GROUPS).filter_map(group_from).collect();
    Ok(HitsLayer {
        lang: str_of(o, "lang"),
        wordlist: str_of(o, "wordlist"),
        wordlist_file: str_of(o, "wordlist_file"),
        subtitle: subtitle_stamp(o.get("subtitle")),
        taxonomy_version: str_of(o, "taxonomy_version"),
        rubric_version: str_of(o, "rubric_version"),
        model: str_of(o, "model"),
        skipped: items.len().saturating_sub(groups.len()),
        groups,
    })
}

#[cfg(test)]
mod tests {
    use super::{MASK, parse_hits};
    use crate::testutil::fixture;

    #[test]
    fn the_real_en_cut_parses_with_times_in_milliseconds() {
        let raw = fixture("en-hits.json");
        let layer = parse_hits(raw.as_bytes()).expect("parses");
        assert_eq!(layer.lang.as_deref(), Some("en"));
        assert_eq!(layer.skipped, 0);
        // every group in the file comes through
        assert_eq!(layer.groups.len(), raw.matches("\"id\": \"hit_").count());
        let hell = layer.groups.iter().find(|g| g.id.as_deref() == Some("hit_f34ff058")).expect("the hell hit");
        assert_eq!((hell.start_ms, hell.end_ms), (Some(664_320), Some(664_560)));
        assert_eq!(hell.tier, Some(1));
        assert_eq!(hell.located.first().map(|l| (l.start_ms, l.end_ms)), Some((664_320, 664_560)));
        assert_eq!(hell.entries, ["en.prof.hell"]);
        assert!(layer.subtitle.as_deref().is_some_and(|s| s.starts_with("en.srt:e22d923f39")));
    }

    #[test]
    fn a_subtitle_only_hit_has_no_transcript_text() {
        let layer = parse_hits(fixture("en-hits.json").as_bytes()).expect("parses");
        let g = layer.groups.iter().find(|g| g.id.as_deref() == Some("hit_f1e03923")).expect("subtitle-only hit");
        assert!(g.text.is_empty());
        assert_eq!(g.status.as_deref(), Some("subtitle_only"));
    }

    #[test]
    fn the_fr_slice_parses_too() {
        let layer = parse_hits(fixture("fr-hits.json").as_bytes()).expect("parses");
        assert_eq!(layer.lang.as_deref(), Some("fr"));
        assert!(!layer.groups.is_empty());
    }

    /// The fixtures hold no restricted group, so this flips the flag on a real one.
    #[test]
    fn a_restricted_group_never_carries_its_text_or_its_words() {
        let mut v: serde_json::Value = serde_json::from_str(&fixture("en-hits.json")).expect("json");
        let group = v["groups"][2].as_object_mut().expect("group");
        group.insert("restricted".into(), serde_json::json!(true));
        let raw = v.to_string();
        let layer = parse_hits(raw.as_bytes()).expect("parses");
        let g = layer.groups.get(2).expect("group 2");
        assert!(g.restricted);
        assert!(!g.text.is_empty() && g.text.values().all(|t| t == MASK), "{:?}", g.text);
        // The transcript lines are gone from everything the group serializes. (Entry ids such as
        // `en.prof.shit_stem` stay on purpose: they are word-list ids, not text, see decisions.md.)
        let shown = serde_json::to_string(g).expect("serialize");
        for leak in ["deep", "We're"] {
            assert!(!shown.contains(leak), "{leak} leaked: {shown}");
        }
    }

    #[test]
    fn a_slur_category_or_entry_is_masked_even_when_the_flag_is_missing() {
        let by_category = br#"{"groups":[{"id":"hit_a","category":"language.slurs_hate","text":{"turbo":"SECRET"}}]}"#;
        let by_entry = br#"{"groups":[{"id":"hit_b","category":"profanity","entries":["en.slur.x"],"text":{"turbo":"SECRET"}}]}"#;
        for raw in [&by_category[..], &by_entry[..]] {
            let layer = parse_hits(raw).expect("parses");
            let g = layer.groups.first().expect("group");
            assert!(g.restricted);
            assert_eq!(g.text.get("turbo").map(String::as_str), Some(MASK));
        }
    }

    #[test]
    fn hostile_items_are_skipped_or_nulled_not_fatal() {
        let raw = br#"{"groups":[3,"x",null,{"id":"hit_ok","start":-5,"end":1e30,"tier":9,"count":99999999999,"text":{"a":5,"b":"kept"},
            "located":[{"start":2,"end":1},{"start":1,"end":2}]}]}"#;
        let layer = parse_hits(raw).expect("parses");
        assert_eq!(layer.skipped, 3);
        let g = layer.groups.first().expect("the one good group");
        assert_eq!((g.start_ms, g.end_ms, g.tier), (None, None, None));
        assert_eq!(g.count, Some(u32::MAX));
        assert_eq!(g.text.len(), 1);
        assert_eq!(g.located.len(), 1);
    }

    #[test]
    fn a_non_object_file_is_an_error() {
        for raw in ["[]", "3", "not json", ""] {
            assert!(parse_hits(raw.as_bytes()).is_err(), "{raw:?}");
        }
    }
}
