//! WC14b: the restricted word list is the main protection, not the whole transcript line.
//! This test should FAIL on the digest-only implementation: the restricted group's text is a full
//! line, and the restricted word comes from the word list named by hits.json.

use std::path::{Path, PathBuf};

use afif_library::restricted_checker;
use afif_model::annotations::{Annotation, AnnotationsFile, State, TopicValue};
use afif_review::validate::{IncludeUnvalidated, validate};
use sha2::{Digest as _, Sha256};

const WORD: &str = "placebo";

fn hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn write_json(path: &Path, value: &serde_json::Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn fixture_cut() -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let cut = std::env::temp_dir().join(format!("afif-restricted-{nanos}"));
    let derived = cut.join("audio/derived");
    std::fs::create_dir_all(&derived).unwrap();
    let words_path = cut.join("words.json");
    let words = serde_json::json!({"entries":[{"pattern":WORD,"restricted":true}]});
    write_json(&words_path, &words);
    let words_bytes = std::fs::read(&words_path).unwrap();
    let hits = serde_json::json!({
        "lang": "fr",
        "wordlist_file": words_path.to_string_lossy(),
        "groups": [{"restricted": true, "text": {"turbo": format!("il a dit {WORD} tout fort")}}]
    });
    let hits_bytes = serde_json::to_vec(&hits).unwrap();
    std::fs::write(derived.join("hits.json"), &hits_bytes).unwrap();
    let manifest = serde_json::json!({
        "format": "pipeline.manifest/1",
        "stage": "audio.rebuild",
        "lang": "fr",
        "files": {"hits.json": {"sha256": hex(&hits_bytes), "bytes": hits_bytes.len()}},
        "inputs": {"wordlist_sha256": hex(&words_bytes)}
    });
    write_json(&derived.join("manifest.json"), &manifest);
    cut
}

#[test]
fn a_word_list_pattern_blocks_a_description_containing_it() {
    let cut = fixture_cut();
    let checker = restricted_checker(&cut);
    assert!(checker.verified(), "the word list must be verified");
    let mut file = AnnotationsFile::empty("fr", 0);
    let mut a = Annotation {
        id: "ann_test".to_string(),
        cut: "fr".to_string(),
        span_ms: [1_000, 2_000],
        global: false,
        topic: TopicValue { slug: "language.profanity".to_string(), tier: 1, count: None },
        evidence: Vec::new(),
        evidence_changed: false,
        description: Default::default(),
        detail: Default::default(),
        counterpart: None,
        modality: "audio".to_string(),
        modality_override: false,
        state: State::Validated.as_str().to_string(),
        created_ms: 0,
        updated_ms: 0,
        reviewed_ms: None,
        created_by: "owner".to_string(),
        reviewed_by: None,
        tags: Vec::new(),
        extra: Default::default(),
    };
    a.description.insert("fr".to_string(), Some(format!("il a dit {WORD}")));
    file.annotations.push(a);
    let issues = validate(&file, IncludeUnvalidated::No, Some("fr"), &checker);
    assert!(issues.iter().any(|i| i.code == "restricted_text"), "{issues:?}");
    let _ = std::fs::remove_dir_all(&cut);
}
