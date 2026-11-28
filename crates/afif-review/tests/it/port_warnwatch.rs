use afif_model::annotations::{Annotation, State, TopicValue};
use afif_review::overlap::{self, Span};
use afif_review::template;
use afif_review::{AnnotationPatch, AnnotationStore};

fn ann(id: &str, slug: &str, start: i64, end: i64) -> Annotation {
    Annotation {
        id: id.to_string(),
        cut: "en".to_string(),
        span_ms: [start, end],
        global: false,
        topic: TopicValue { slug: slug.to_string(), tier: 1, count: None },
        evidence: Vec::new(),
        evidence_changed: false,
        description: Default::default(),
        detail: Default::default(),
        counterpart: None,
        modality: "audio".to_string(),
        modality_override: false,
        state: State::Draft.as_str().to_string(),
        created_ms: 0,
        updated_ms: 0,
        reviewed_ms: None,
        created_by: "owner".to_string(),
        reviewed_by: None,
        tags: Vec::new(),
        extra: Default::default(),
    }
}

fn span(id: &str, slug: &str, start: i64, end: i64) -> Span {
    Span { id: id.to_string(), slug: slug.to_string(), start_ms: start, end_ms: end }
}

#[test]
fn overlap_warnwatch_touching_and_overlap() {
    let a = span("a", "language.profanity", 0, 100);
    let b = span("b", "language.profanity", 100, 200);
    let c = span("c", "language.profanity", 50, 150);
    assert!(!overlap::overlaps(&a, &b));
    assert!(overlap::overlaps(&a, &c));
    assert!(!overlap::overlaps(&a, &a));
}

#[test]
fn overlap_warnwatch_lane_order_follows_taxonomy() {
    let items = [
        span("ann_innuendo", "sex.innuendo", 857_599, 866_032),
        span("ann_kiss", "sex.kissing_romance", 891_682, 907_990),
        span("p", "language.profanity", 0, 100),
    ];
    let lanes = overlap::lanes_for(&items);
    let slugs: Vec<&str> = lanes.iter().map(|l| l.slug.as_str()).collect();
    assert_eq!(slugs, ["sex.kissing_romance", "sex.innuendo", "language.profanity"]);
}

#[test]
fn overlap_warnwatch_same_topic_overlap_gets_second_row() {
    let a = span("a", "language.profanity", 0, 100);
    let b = span("b", "language.profanity", 50, 150);
    let lanes = overlap::lanes_for(&[a, b, span("k", "sex.kissing_romance", 0, 10)]);
    let prof = lanes.iter().find(|l| l.slug == "language.profanity").expect("missing lane");
    assert_eq!(prof.row_count, 2);
    assert_ne!(prof.row_of_id("a"), prof.row_of_id("b"));
}

#[test]
fn overlap_warnwatch_pack_rows_depth_and_touching() {
    let items = [span("a", "x.y", 0, 100), span("b", "x.y", 10, 20), span("c", "x.y", 30, 40), span("d", "x.y", 60, 160)];
    let (rows, count) = overlap::pack_rows(&items);
    assert_eq!(count, 2);
    let row = |id: &str| rows.iter().find(|(i, _)| i == id).map(|(_, r)| *r).ok_or("missing row").expect("row");
    assert_eq!(row("b"), row("c"));
    assert_ne!(row("a"), row("b"));
    assert_eq!(row("d"), row("b"));
    let (_, count2) = overlap::pack_rows(&[span("a", "x.y", 0, 100), span("b", "x.y", 100, 200)]);
    assert_eq!(count2, 1);
}

#[test]
fn overlap_warnwatch_clusters_transitive() {
    let a = span("a", "x.y", 0, 100);
    let b = span("b", "x.z", 50, 150);
    let c = span("c", "x.w", 120, 200);
    let d = span("d", "x.v", 500, 600);
    let items = [a.clone(), b.clone(), c.clone(), d.clone()];
    let cs = overlap::clusters(&items);
    assert_eq!(cs.len(), 2);
    let mut first: Vec<&str> = cs[0].iter().map(|s| s.id.as_str()).collect();
    first.sort_unstable();
    assert_eq!(first, ["a", "b", "c"]);
    let mut sib_ids: Vec<&str> = overlap::siblings_of("b", &items).iter().map(|s| s.id.as_str()).collect();
    sib_ids.sort_unstable();
    assert_eq!(sib_ids, ["a", "c"]);
}

#[test]
fn overlap_warnwatch_same_topic_overlaps_report_pairs() {
    let anns = vec![ann("a", "language.profanity", 0, 100), ann("b", "language.profanity", 10, 20), ann("c", "language.profanity", 30, 40)];
    let errs = overlap::same_topic_overlaps(&anns);
    assert_eq!(errs.len(), 2);
    assert!(overlap::same_topic_overlaps(&[ann("a", "language.profanity", 0, 100), ann("b", "sex.kissing_romance", 10, 20)]).is_empty());
    assert!(overlap::same_topic_overlaps(&[ann("a", "language.profanity", 0, 100), ann("b", "language.profanity", 100, 200)]).is_empty());
}

#[test]
fn description_warnwatch_template_and_apply_rules() {
    assert_eq!(template::description_for("language.profanity", "en"), "Swearing and strong language");
    assert_eq!(template::description_for("language.profanity", "fr"), "Jurons et langage grossier");
    let mut desc = afif_model::annotations::LocaleText::new();
    desc.insert("en".to_string(), Some("Swearing and strong language".to_string()));
    desc.insert("fr".to_string(), Some("".to_string()));
    template::apply_topic(&mut desc, Some("language.profanity"), "sex.kissing_romance", "en");
    assert_eq!(desc.get("en").and_then(|v| v.as_deref()), Some("Kissing, romantic touching"));
    assert_eq!(desc.get("fr").and_then(|v| v.as_deref()), Some(""));

    let mut hand = afif_model::annotations::LocaleText::new();
    hand.insert("en".to_string(), Some("Dad says it in anger, twice.".to_string()));
    template::apply_topic(&mut hand, Some("language.profanity"), "sex.kissing_romance", "en");
    assert_eq!(hand.get("en").and_then(|v| v.as_deref()), Some("Dad says it in anger, twice."));
}

fn temp_dir(name: &str) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let mut p = std::env::temp_dir();
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    p.push(format!("afif-review-port-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p)?;
    Ok(p)
}

#[test]
fn annotations_warnwatch_create_update_delete_undo_redo_on_disk() -> Result<(), Box<dyn std::error::Error>> {
    let dir = temp_dir("ann")?;
    let mut store = AnnotationStore::load(&dir, 0).map_err(|e| format!("{e}"))?;
    let patch = AnnotationPatch {
        span_ms: Some([147_460, 147_700]),
        slug: Some("language.profanity".to_string()),
        tier: Some(1),
        count: Some(Some(1)),
        ..AnnotationPatch::default()
    };
    let id = "ann_1".to_string();
    let out = store.create(&patch, id.clone(), 10).map_err(|e| format!("{e}"))?;
    let a = out.after.ok_or("missing after")?;
    assert_eq!(a.state, "draft");
    assert_eq!(a.modality, "audio");
    assert_eq!(a.description.get("en").and_then(|v| v.as_deref()), Some("Swearing and strong language"));

    let upd = AnnotationPatch {
        span_ms: Some([207_750, 211_570]),
        slug: Some("language.profanity".to_string()),
        tier: Some(2),
        count: Some(Some(1)),
        ..AnnotationPatch::default()
    };
    store.update(&id, &upd, 20).map_err(|e| format!("{e}"))?;
    store.delete(&id, 30).map_err(|e| format!("{e}"))?;
    assert!(store.file().annotations.is_empty());
    store.undo(40).map_err(|e| format!("{e}"))?;
    assert_eq!(store.file().annotations.len(), 1);
    store.undo(50).map_err(|e| format!("{e}"))?;
    assert_eq!(store.file().annotations[0].span_ms, [147_460, 147_700]);
    store.undo(60).map_err(|e| format!("{e}"))?;
    assert!(store.file().annotations.is_empty());
    store.redo(70).map_err(|e| format!("{e}"))?;
    assert_eq!(store.file().annotations.len(), 1);

    let store2 = AnnotationStore::load(&dir, 80).map_err(|e| format!("{e}"))?;
    assert_eq!(store2.file().annotations.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
