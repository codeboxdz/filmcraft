//! L3: `classification.json` writer (`warnwatch.classification/1`).
//!
//! Field names, key order and rules match Warnwatch's export so a file from either app diffs clean
//! except `generated_ms`. The writer never reads a cut directly: the engine passes the annotations
//! file, cut locale and generation time, and confines the output path.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use afif_model::annotations::AnnotationsFile;
use afif_review::validate::{IncludeUnvalidated, included_status};
use serde::Serialize;

pub const CLASSIFICATION_FORMAT: &str = "warnwatch.classification/1";

#[derive(Debug, Serialize)]
pub struct ClassifiedEvent {
    pub id: String,
    pub title_id: Option<String>,
    pub version_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<i64>,
    pub topic: String,
    pub severity: u8,
    pub start_ms: i64,
    pub end_ms: i64,
    pub modality: String,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    pub description: String,
    pub descriptions: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cue: Option<String>,
    pub source: String,
    pub status: String,
    pub taxonomy_version: String,
    pub rubric_version: String,
    pub created_ms: i64,
    pub created_by: String,
    pub updated_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_by: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CategorySummary {
    pub peak: u8,
    pub count: u32,
    pub total_seconds: f64,
    pub frequency: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ClassificationFile {
    pub format: String,
    pub cut: String,
    pub title_id: Option<String>,
    pub version_id: Option<String>,
    pub taxonomy_version: String,
    pub rubric_version: String,
    pub generated_ms: i64,
    pub source: String,
    pub events: Vec<ClassifiedEvent>,
    pub summary: BTreeMap<String, CategorySummary>,
}

fn build_event(a: &afif_model::annotations::Annotation, locale: &str, status: &str, taxonomy_version: &str) -> ClassifiedEvent {
    let descriptions =
        a.description.iter().filter_map(|(loc, t)| t.as_deref().filter(|s| !s.trim().is_empty()).map(|s| (loc.clone(), s.to_string()))).collect();
    let description = a.description.get(locale).and_then(|t| t.as_deref()).unwrap_or_default().to_string();
    let detail = a.detail.get(locale).and_then(|t| t.as_deref()).filter(|s| !s.trim().is_empty()).map(str::to_string);
    ClassifiedEvent {
        id: a.id.clone(),
        title_id: None,
        version_id: None,
        season: None,
        episode: None,
        topic: a.topic.slug.clone(),
        severity: a.topic.tier,
        start_ms: a.span_ms[0],
        end_ms: a.span_ms[1],
        modality: a.modality.clone(),
        tags: a.tags.clone(),
        count: a.topic.count,
        description,
        descriptions,
        detail,
        cue: None,
        source: "human".to_string(),
        status: status.to_string(),
        taxonomy_version: taxonomy_version.to_string(),
        rubric_version: afif_taxonomy::RUBRIC_VERSION.to_string(),
        created_ms: a.created_ms,
        created_by: a.created_by.clone(),
        updated_ms: a.updated_ms,
        reviewed_ms: a.reviewed_ms,
        reviewed_by: a.reviewed_by.clone(),
    }
}

fn build_summary(events: &[ClassifiedEvent]) -> BTreeMap<String, CategorySummary> {
    let mut out: BTreeMap<String, CategorySummary> = BTreeMap::new();
    let mut spans: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
    for ev in events {
        let cat = ev.topic.split('.').next().unwrap_or("").to_string();
        let entry = out.entry(cat.clone()).or_insert(CategorySummary { peak: 0, count: 0, total_seconds: 0.0, frequency: None });
        entry.peak = entry.peak.max(ev.severity);
        entry.count += 1;
        spans.entry(cat).or_default().push((ev.start_ms, ev.end_ms));
    }
    for (cat, mut ranges) in spans {
        ranges.sort();
        let mut merged: Vec<(i64, i64)> = Vec::new();
        for (s, e) in ranges {
            if e <= s {
                continue;
            }
            match merged.last_mut() {
                Some(last) if s <= last.1 => last.1 = last.1.max(e),
                _ => merged.push((s, e)),
            }
        }
        let total_ms: i64 = merged.iter().map(|(s, e)| e - s).sum();
        if let Some(entry) = out.get_mut(&cat) {
            entry.total_seconds = total_ms as f64 / 1000.0;
        }
    }
    out
}

/// Build the export record. Validation and path confinement belong to the engine.
#[must_use]
pub fn build(file: &AnnotationsFile, include: IncludeUnvalidated, locale: &str, generated_ms: i64) -> ClassificationFile {
    let mut included: Vec<_> = file.annotations.iter().collect();
    included.retain(|a| included_status(&a.state, include).is_some());
    included.sort_by_key(|a| (a.span_ms[0], a.span_ms[1]));
    let events = included
        .iter()
        .filter_map(|a| included_status(&a.state, include).map(|status| build_event(a, locale, status, &file.taxonomy_version)))
        .collect::<Vec<_>>();
    let summary = build_summary(&events);
    ClassificationFile {
        format: CLASSIFICATION_FORMAT.to_string(),
        cut: file.cut.clone(),
        title_id: None,
        version_id: None,
        taxonomy_version: file.taxonomy_version.clone(),
        rubric_version: afif_taxonomy::RUBRIC_VERSION.to_string(),
        generated_ms,
        source: "human".to_string(),
        events,
        summary,
    }
}

/// Atomic write: temp in the same directory, fsync, rename.
pub fn write_atomic(path: &Path, value: &ClassificationFile) -> std::result::Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let parent = path.parent().ok_or_else(|| "classification path has no parent".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tmp = parent.join(format!(".classification.json.tmp-{}-{nanos}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("cannot create temp: {e}"))?;
        f.write_all(&bytes).map_err(|e| format!("cannot write temp: {e}"))?;
        f.sync_all().map_err(|e| format!("cannot fsync temp: {e}"))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot rename temp: {e}")
    })
}
