use std::fs;
use std::path::{Path, PathBuf};

use afif_model::annotations::{ANNOTATIONS_FORMAT, AnnotationsFile};
use afif_review::{AnnotationPatch, AnnotationStore, ReviewError};

fn temp_dir(name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut p = std::env::temp_dir();
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    p.push(format!("afif-review-it-{name}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p)?;
    Ok(p)
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else if ty.is_file() {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

fn fixture_cut() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04")
}

#[test]
fn loads_real_warnwatch_annotations_and_round_trips() -> Result<(), Box<dyn std::error::Error>> {
    let src = fixture_cut();
    let dir = temp_dir("compat")?;
    let cut = dir.join("cut");
    copy_dir(&src, &cut)?;

    let store = AnnotationStore::load(&cut, 0).map_err(|e| format!("load: {e}"))?;
    assert_eq!(store.file().format, ANNOTATIONS_FORMAT);
    assert!(!store.file().annotations.is_empty());

    // Round-trip through our writer on a temp copy.
    store.save().map_err(|e| format!("save: {e}"))?;
    let store2 = AnnotationStore::load(&cut, 0).map_err(|e| format!("reload: {e}"))?;
    assert_eq!(store.file().annotations.len(), store2.file().annotations.len());
    assert_eq!(store.file().cut, store2.file().cut);

    // Validate should not crash and should return issues as data.
    let issues = afif_review::validate::validate(
        store2.file(),
        afif_review::validate::IncludeUnvalidated::No,
        Some("fr"),
        &afif_library::RestrictedChecker::unverified(),
    );
    let _ = issues.len();

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn history_status_reads_real_warnwatch_history() -> Result<(), Box<dyn std::error::Error>> {
    let src = fixture_cut();
    let dir = temp_dir("history")?;
    let cut = dir.join("cut");
    copy_dir(&src, &cut)?;

    let store = AnnotationStore::load(&cut, 0).map_err(|e| format!("load: {e}"))?;
    let (entries, can_undo) = store.history_status().map_err(|e| format!("history: {e}"))?;
    assert!(entries > 0, "fixture has history lines");
    let _ = can_undo;

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn missing_annotations_file_loads_as_empty() -> Result<(), Box<dyn std::error::Error>> {
    let dir = temp_dir("empty")?;
    let store = AnnotationStore::load(&dir, 123).map_err(|e| format!("load: {e}"))?;
    assert_eq!(store.file().format, ANNOTATIONS_FORMAT);
    assert!(store.file().annotations.is_empty());
    assert_eq!(store.file().updated_ms, 123);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn a_new_annotation_prefills_only_the_cut_locale_like_a_real_warnwatch_one() -> Result<(), Box<dyn std::error::Error>> {
    let reference: AnnotationsFile = serde_json::from_slice(&fs::read(fixture_cut().join("review/annotations.json"))?)?;
    let real = reference.annotations.first().ok_or("the Warnwatch fixture has no annotation")?;
    let dir = temp_dir("locale")?;
    let mut store = AnnotationStore::load(&dir, 0).map_err(|e| format!("load: {e}"))?;
    let patch = AnnotationPatch {
        cut_locale: "fr".to_string(),
        span_ms: Some([1, 2]),
        slug: Some(real.topic.slug.clone()),
        tier: Some(real.topic.tier),
        ..AnnotationPatch::default()
    };
    let made = store.create(&patch, "ann_locale".to_string(), 1).map_err(|e| format!("create: {e}"))?;
    let ann = made.after.ok_or("the annotation was not created")?;
    for (locale, text) in &real.description {
        if text.as_deref().is_some_and(|t| !t.is_empty()) {
            assert_eq!(ann.description.get(locale).and_then(|v| v.as_deref()), text.as_deref(), "locale {locale}");
        } else {
            assert!(ann.description.get(locale).and_then(|v| v.as_deref()).is_none_or(str::is_empty), "locale {locale} must stay pending");
        }
    }
    assert!(ann.description.contains_key("fr"), "the cut locale gets a template");
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn unsupported_format_is_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let dir = temp_dir("badfmt")?;
    fs::create_dir_all(dir.join("review"))?;
    fs::write(dir.join("review/annotations.json"), r#"{"format":"nope","annotations":[]}"#)?;
    let err = AnnotationStore::load(&dir, 0).unwrap_err();
    assert!(matches!(err, ReviewError::UnsupportedFormat { .. }));
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
