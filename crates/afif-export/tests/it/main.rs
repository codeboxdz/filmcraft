//! Behaviour tests for the Warnwatch-compatible classification writer, on the real FR fixture.

use std::path::PathBuf;

use afif_export::{ClassificationFile, build, write_atomic};
use afif_library::RestrictedChecker;
use afif_model::annotations::{AnnotationsFile, State};
use afif_review::validate::{IncludeUnvalidated, validate};

fn fixture() -> AnnotationsFile {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/review-fr-s01e04/review/annotations.json");
    let text = std::fs::read_to_string(path).expect("real fixture");
    serde_json::from_str(&text).expect("parse fixture")
}

fn export(f: &AnnotationsFile, include: IncludeUnvalidated, generated_ms: i64) -> ClassificationFile {
    build(f, include, "fr", generated_ms)
}

#[test]
fn drafts_are_excluded_then_exported_as_draft_with_the_toggle() {
    let f = fixture();
    assert!(f.annotations.iter().all(|a| a.state == State::Draft.as_str()), "fixture is all drafts");
    assert!(export(&f, IncludeUnvalidated::No, 1).events.is_empty());
    let preview = export(&f, IncludeUnvalidated::AsDraft, 1);
    assert_eq!(preview.events.len(), f.annotations.len());
    assert!(preview.events.iter().all(|e| e.status == "draft"));
}

#[test]
fn validated_becomes_verified_and_disputed_stays_disputed() {
    let mut f = fixture();
    f.annotations[0].state = State::Validated.as_str().to_string();
    f.annotations[1].state = State::Disputed.as_str().to_string();
    let out = export(&f, IncludeUnvalidated::No, 1);
    assert_eq!(out.events.len(), 2);
    assert_eq!(out.events[0].status, "verified");
    assert_eq!(out.events[1].status, "disputed");
    assert!(out.events.iter().all(|e| e.topic.contains('.')));
    assert!(out.events.iter().all(|e| e.severity >= 1 && e.severity <= 4));
}

#[test]
fn two_exports_differ_only_in_generated_ms_and_touch_no_other_file() {
    let mut f = fixture();
    for a in &mut f.annotations {
        a.state = State::Validated.as_str().to_string();
    }
    let temp =
        std::env::temp_dir().join(format!("afif-export-{:?}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
    let _ = std::fs::create_dir_all(&temp);
    let other = temp.join("annotations.json");
    std::fs::write(&other, serde_json::to_string_pretty(&f).unwrap()).unwrap();
    let path = temp.join("classification.json");
    write_atomic(&path, &export(&f, IncludeUnvalidated::No, 1)).unwrap();
    let first = std::fs::read(&path).unwrap();
    write_atomic(&path, &export(&f, IncludeUnvalidated::No, 2)).unwrap();
    let second = std::fs::read(&path).unwrap();
    let strip = |bytes: &[u8]| -> String {
        let mut v: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        v["generated_ms"] = serde_json::Value::Null;
        v.to_string()
    };
    assert_eq!(strip(&first), strip(&second), "only generated_ms may differ");
    assert_eq!(std::fs::read(&other).unwrap(), serde_json::to_string_pretty(&f).unwrap().into_bytes());
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn validator_rules_on_real_annotations() {
    let mut f = fixture();
    for a in &mut f.annotations {
        a.state = State::Validated.as_str().to_string();
        a.description.insert("fr".to_string(), Some("Factual description".to_string()));
    }
    let no_issues = validate(&f, IncludeUnvalidated::No, Some("fr"), &RestrictedChecker::unverified());
    assert!(!no_issues.iter().any(|i| i.severity == afif_review::validate::Severity::Error), "{no_issues:?}");

    f.annotations[0].span_ms = [9_000, 1_000];
    assert!(validate(&f, IncludeUnvalidated::No, Some("fr"), &RestrictedChecker::unverified()).iter().any(|i| i.code == "bad_span"));
    f.annotations[0].span_ms = [1_000, 1_000];
    assert!(validate(&f, IncludeUnvalidated::No, Some("fr"), &RestrictedChecker::unverified()).iter().any(|i| i.code == "bad_span"));

    let mut overlap = f.clone();
    for a in &mut overlap.annotations {
        a.span_ms = [1_000, 3_000];
    }
    let issues = validate(&overlap, IncludeUnvalidated::No, Some("fr"), &RestrictedChecker::unverified());
    assert!(issues.iter().any(|i| i.code == "topic_overlap"));

    let mut touching = f.clone();
    touching.annotations[0].span_ms = [1_000, 2_000];
    touching.annotations[1].span_ms = [2_000, 3_000];
    assert!(!validate(&touching, IncludeUnvalidated::No, Some("fr"), &RestrictedChecker::unverified()).iter().any(|i| i.code == "topic_overlap"));
}

#[test]
fn remaining_ported_validator_and_summary_cases() {
    use afif_review::validate::Severity;
    let mut f = fixture();
    for a in &mut f.annotations {
        a.state = State::Validated.as_str().to_string();
        a.description.insert("fr".to_string(), Some("Factual description".to_string()));
    }
    let checker = RestrictedChecker::unverified();

    // locale_unknown is a warning, never silently clean.
    let issues = validate(&f, IncludeUnvalidated::No, None, &checker);
    assert!(issues.iter().any(|i| i.code == "locale_unknown" && i.severity == Severity::Warning));
    assert!(issues.iter().any(|i| i.code == "restricted_vocabulary_unverified"));

    f.annotations[0].global = true;
    assert!(validate(&f, IncludeUnvalidated::No, Some("fr"), &checker).iter().any(|i| i.code == "global_span"));
    f.annotations[0].global = false;

    f.annotations[0].description.insert("fr".to_string(), Some("x".repeat(141)));
    assert!(validate(&f, IncludeUnvalidated::No, Some("fr"), &checker).iter().any(|i| i.code == "description_too_long"));
    f.annotations[0].description.insert("fr".to_string(), Some("Factual description".to_string()));

    f.annotations[0].span_ms = [1_000, 2_000];
    f.annotations[1].span_ms = [2_500, 3_000];
    assert!(validate(&f, IncludeUnvalidated::No, Some("fr"), &checker).iter().any(|i| i.code == "merge_candidates"));

    // Summary counts a second once per category: overlapping spans are a union.
    for a in f.annotations.iter_mut().skip(2) {
        a.state = State::Draft.as_str().to_string();
    }
    f.annotations[0].span_ms = [0, 10_000];
    f.annotations[1].span_ms = [5_000, 15_000];
    let out = export(&f, IncludeUnvalidated::No, 1);
    let cat = &out.summary["language"];
    assert!((cat.total_seconds - 15.0).abs() < 1e-9, "{cat:?}");
}
