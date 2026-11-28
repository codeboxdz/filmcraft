//! Validation for review annotations (Warnwatch export/validator rules, local preflight).
//!
//! The validator reports problems; it does not mutate. It is used before export and by UI hints.
//! It must never leak restricted text in messages.

use afif_model::annotations::{Annotation, AnnotationsFile, Modality, State};
use afif_taxonomy::{MAX_DESCRIPTION_CHARS, tag_allowed};

use crate::overlap::same_topic_overlaps;

/// Validation severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A single validation issue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    /// Stable-ish code for tests/UI.
    pub code: &'static str,
    /// Human-readable message, safe to display.
    pub message: String,
    /// Annotation id, when the issue is about a specific annotation.
    pub annotation_id: Option<String>,
}

impl Issue {
    fn error(code: &'static str, message: impl Into<String>, annotation_id: Option<String>) -> Self {
        Self { severity: Severity::Error, code, message: message.into(), annotation_id }
    }
    fn warning(code: &'static str, message: impl Into<String>, annotation_id: Option<String>) -> Self {
        Self { severity: Severity::Warning, code, message: message.into(), annotation_id }
    }
}

/// Validate a full annotations file.
#[must_use]
pub fn validate(file: &AnnotationsFile) -> Vec<Issue> {
    let mut issues = Vec::new();
    if file.format != afif_model::annotations::ANNOTATIONS_FORMAT {
        issues.push(Issue::error("format", format!("unsupported annotations format {:?}", file.format), None));
    }
    for a in &file.annotations {
        validate_annotation(a, &mut issues);
    }
    for ov in same_topic_overlaps(&file.annotations) {
        issues.push(Issue::error("same_topic_overlap", format!("annotations {} and {} overlap in {}", ov.a, ov.b, ov.slug), Some(ov.b.clone())));
    }
    issues
}

fn validate_annotation(a: &Annotation, issues: &mut Vec<Issue>) {
    let id = Some(a.id.clone());
    let start = a.start_ms();
    let end = a.end_ms();
    if end <= start {
        issues.push(Issue::error("span", format!("span [{start}, {end}] is not a positive ms range"), id.clone()));
    }
    if a.topic.slug.trim().is_empty() || !afif_taxonomy::exists(&a.topic.slug) {
        issues.push(Issue::error("topic", "unknown topic slug".to_string(), id.clone()));
    }
    if !(1..=4).contains(&a.topic.tier) {
        issues.push(Issue::error("tier", format!("tier {} is outside 1-4", a.topic.tier), id.clone()));
    }
    if State::parse(&a.state).is_none() {
        issues.push(Issue::error("state", format!("invalid state {:?}", a.state), id.clone()));
    }
    if !a.modality.is_empty() && Modality::parse(&a.modality).is_none() {
        issues.push(Issue::error("modality", format!("invalid modality {:?}", a.modality), id.clone()));
    }
    if a.modality_override && Modality::parse(&a.modality).is_none() {
        issues.push(Issue::error("modality_override", "modality_override requires a valid modality".to_string(), id.clone()));
    }
    for (loc, value) in &a.description {
        if loc != "en" && loc != "fr" {
            issues.push(Issue::warning("locale", format!("unsupported description locale {:?}", loc), id.clone()));
            continue;
        }
        let Some(text) = value else { continue };
        let len = text.chars().count();
        if len > MAX_DESCRIPTION_CHARS {
            issues.push(Issue::error("description_len", format!("description.{loc} is {len} characters (max {MAX_DESCRIPTION_CHARS})"), id.clone()));
        }
    }
    if a.topic.slug.trim().is_empty() {
        // already reported
    } else if afif_taxonomy::exists(&a.topic.slug) {
        for tag in &a.tags {
            if !tag_allowed(&a.topic.slug, tag) {
                issues.push(Issue::error("tag", format!("tag {:?} is not allowed for {:?}", tag, a.topic.slug), id.clone()));
            }
        }
    }
    if a.created_ms < 0 || a.updated_ms < 0 {
        issues.push(Issue::warning("timestamp", "negative timestamp".to_string(), id));
    }
}

#[cfg(test)]
mod tests {
    use afif_model::annotations::{Annotation, AnnotationsFile, State, TopicValue};

    use super::*;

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

    #[test]
    fn detects_common_problems() {
        let mut f = AnnotationsFile::empty("en", 0);
        let mut bad = ann("a", "nope.nope", 200, 100);
        bad.topic.tier = 9;
        bad.state = "bogus".to_string();
        bad.modality = "weird".to_string();
        bad.description.insert("en".to_string(), Some("x".repeat(141)));
        f.annotations.push(bad);
        let issues = validate(&f);
        assert!(issues.iter().any(|i| i.code == "span"));
        assert!(issues.iter().any(|i| i.code == "topic"));
        assert!(issues.iter().any(|i| i.code == "tier"));
        assert!(issues.iter().any(|i| i.code == "state"));
        assert!(issues.iter().any(|i| i.code == "modality"));
        assert!(issues.iter().any(|i| i.code == "description_len"));
    }

    #[test]
    fn detects_same_topic_overlap() {
        let mut f = AnnotationsFile::empty("en", 0);
        f.annotations.push(ann("a", "language.profanity", 0, 100));
        f.annotations.push(ann("b", "language.profanity", 50, 150));
        let issues = validate(&f);
        assert!(issues.iter().any(|i| i.code == "same_topic_overlap"));
    }
}
