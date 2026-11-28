//! Review commands: the human annotation layer over one cut's review files.
//!
//! Everything here is a registered engine command so the UI, CLI, control channel and MCP can all
//! make and list annotations. Only `<cut>/review/**` is written, through `afif-review`'s atomic
//! store; a cut's `audio/**` is never read here. The panel supplies the hit's masked summary (span,
//! topic, tier and durable ref), which came from `afif-library` behind its manifest gate.

use std::path::PathBuf;

use afif_review::{AnnotationPatch, AnnotationStore, new_annotation_id};
use serde_json::{Value, json};

use crate::commands::bad;
use crate::{Result, Session};

fn cut_dir(p: &Value) -> crate::Result<PathBuf> {
    let Some(cut_arg) = p.get("cutDir").and_then(Value::as_str) else {
        return Err(bad("review", "need cutDir"));
    };
    let cut = PathBuf::from(cut_arg);
    if !cut.is_dir() || !cut.join("review").is_dir() {
        return Err(bad("review", "cutDir must be a cut folder with a review directory"));
    }
    Ok(cut)
}

/// Read the cut's annotations. A query: it changes nothing and writes nothing.
pub(crate) fn annotations(_s: &mut Session, p: &Value) -> Result<Value> {
    let cut = cut_dir(p)?;
    let now = now_ms();
    let store = AnnotationStore::load(&cut, now).map_err(|e| bad("review.annotations", e.to_string()))?;
    let list = serde_json::to_value(&store.file().annotations).map_err(|e| bad("review.annotations", e.to_string()))?;
    Ok(json!({"annotations": list}))
}

/// Undo the newest annotation change, through the store's own history.
pub(crate) fn undo(_s: &mut Session, p: &Value) -> Result<Value> {
    let cut = cut_dir(p)?;
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad("review.undo", e.to_string()))?;
    let out = store.undo(now).map_err(|e| bad("review.undo", e.to_string()))?;
    Ok(json!({"undone": out.undone, "undoRef": out.undo_ref}))
}

/// Redo the newest undone annotation change.
pub(crate) fn redo(_s: &mut Session, p: &Value) -> Result<Value> {
    let cut = cut_dir(p)?;
    let now = now_ms();
    let mut store = AnnotationStore::load(&cut, now).map_err(|e| bad("review.redo", e.to_string()))?;
    let out = store.redo(now).map_err(|e| bad("review.redo", e.to_string()))?;
    Ok(json!({"redone": out.redone_undo, "redoRef": out.redo_ref}))
}

/// Create one annotation from a review-list hit. One topic, the hit's span, and a `hit:` evidence
/// ref that survives pipeline re-runs (the pipeline's carry-over id is never re-minted).
pub(crate) fn make_annotation(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.makeAnnotation";
    let cut = cut_dir(p)?;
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

fn now_ms() -> i64 {
    i64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    use afif_model::annotations::AnnotationsFile;
    use serde_json::{Value, json};

    use super::{annotations, make_annotation, redo, undo};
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
}
