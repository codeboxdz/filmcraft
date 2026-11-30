//! Validation for review annotations, mirroring Warnwatch's export preflight.
//!
//! Reports problems; never mutates. Codes and rules match Warnwatch's `validate_annotations`
//! (`tier_range`, `unknown_topic`, `bad_span`, `global_span`, `description_missing`,
//! `description_too_long`, `restricted_text`, `topic_overlap`, `merge_candidates`), with a few
//! extra local codes for format/state/modality/tag/timestamp checks. Restricted vocabulary is
//! supplied as an opaque checker by `afif-library`; no pattern, digest or matched text enters
//! this crate.

use std::collections::BTreeMap;

use afif_library::RestrictedChecker;
use afif_model::annotations::{Annotation, AnnotationsFile, Modality, State};
use afif_taxonomy::{MAX_DESCRIPTION_CHARS, tag_allowed};

/// An annotation counts as included in validation and export only in these states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncludeUnvalidated {
    No,
    AsDraft,
}

/// The spec status an included annotation maps to.
#[must_use]
pub fn included_status(state: &str, include: IncludeUnvalidated) -> Option<&'static str> {
    match state {
        "validated" => Some("verified"),
        "disputed" => Some("disputed"),
        "draft" | "needs_review" | "needs_changes" => match include {
            IncludeUnvalidated::AsDraft => Some("draft"),
            IncludeUnvalidated::No => None,
        },
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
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

const MERGE_GAP_MS: i64 = 10_000;

/// Validate an annotations file for export. `restricted` is an opaque checker.
#[must_use]
pub fn validate(file: &AnnotationsFile, include: IncludeUnvalidated, locale: Option<&str>, restricted: &RestrictedChecker) -> Vec<Issue> {
    let mut issues = Vec::new();
    if file.format != afif_model::annotations::ANNOTATIONS_FORMAT {
        issues.push(Issue::error("format", format!("unsupported annotations format {:?}", file.format), None));
    }
    // An annotation whose state is not one of ours is corrupt data, so it is validated and
    // reported instead of being dropped without a word.
    let included: Vec<&Annotation> =
        file.annotations.iter().filter(|a| included_status(&a.state, include).is_some() || State::parse(&a.state).is_none()).collect();
    if locale.is_none() {
        issues.push(Issue::warning(
            "locale_unknown",
            "cut locale unknown (no audio/derived/hits.json) — the cut-locale description rule could not be checked",
            None,
        ));
    }
    if !restricted.verified() {
        issues.push(Issue::warning(
            "restricted_vocabulary_unverified",
            "restricted vocabulary could not be verified (missing word list, hash mismatch or no manifest) — absence is not proof of a clean description",
            None,
        ));
    }
    for a in &included {
        validate_annotation(a, locale.unwrap_or(""), restricted, &mut issues);
    }
    validate_overlaps(&included, &mut issues);
    issues
}

fn validate_annotation(a: &Annotation, locale: &str, restricted: &RestrictedChecker, issues: &mut Vec<Issue>) {
    let id = Some(a.id.clone());
    let [start, end] = a.span_ms;
    if start < 0 || end <= start {
        issues.push(Issue::error("bad_span", format!("span [{start}, {end}] is not a positive ms range"), id.clone()));
    }
    if a.global {
        issues.push(Issue::error("global_span", "global annotation cannot be exported (no whole-title event record in spec §6)", id.clone()));
    }
    if !(1..=4).contains(&a.topic.tier) {
        issues.push(Issue::error("tier_range", format!("tier {} is outside severity 1–4 (spec §4)", a.topic.tier), id.clone()));
    }
    if a.topic.slug.trim().is_empty() || !afif_taxonomy::exists(&a.topic.slug) {
        issues.push(Issue::error("unknown_topic", format!("topic {:?} is not in taxonomy {}", a.topic.slug, file_taxonomy_placeholder()), id.clone()));
    }
    if State::parse(&a.state).is_none() {
        issues.push(Issue::error("state", format!("invalid state {:?}", a.state), id.clone()));
    }
    if !a.modality.is_empty() && Modality::parse(&a.modality).is_none() {
        issues.push(Issue::error("modality", format!("invalid modality {:?}", a.modality), id.clone()));
    }
    if a.modality_override && Modality::parse(&a.modality).is_none() {
        issues.push(Issue::error("modality_override", "modality_override requires a valid modality", id.clone()));
    }
    let text = a.description.get(locale).and_then(|t| t.as_deref());
    let present = text.is_some_and(|t| !t.trim().is_empty());
    if !present {
        let hint = afif_taxonomy::description_template(&a.topic.slug, locale).map(|t| format!(" — the template is \"{t}\"")).unwrap_or_default();
        issues.push(Issue::error(
            "description_missing",
            format!("description.{locale} is missing or empty (required for the cut locale, F5){hint}"),
            id.clone(),
        ));
    }
    if let Some(text) = text {
        let n = text.chars().count();
        if n > MAX_DESCRIPTION_CHARS {
            issues.push(Issue::error(
                "description_too_long",
                format!("description.{locale} is {n} chars; the cap is {MAX_DESCRIPTION_CHARS} (spec §6)"),
                id.clone(),
            ));
        }
    }
    for (field, map) in [("description", &a.description), ("detail", &a.detail)] {
        for (loc, value) in map {
            if let Some(text) = value
                && restricted.matches(text)
            {
                issues.push(Issue::error("restricted_text", format!("{field}.{loc} contains restricted vocabulary (spec §11)"), id.clone()));
            }
        }
    }
    for tag in &a.tags {
        if !tag_allowed(&a.topic.slug, tag) {
            issues.push(Issue::error("tag", format!("tag {tag:?} is not allowed for {:?}", a.topic.slug), id.clone()));
        }
    }
    if a.created_ms < 0 || a.updated_ms < 0 {
        issues.push(Issue::warning("timestamp", "negative timestamp", id));
    }
}

fn file_taxonomy_placeholder() -> &'static str {
    afif_taxonomy::TAXONOMY_VERSION
}

/// Warnwatch's running-maximum-end rule: strict overlap (touching is legal), and a warning for
/// same-topic same-tier spans less than ~10 s apart. Never auto-merges.
fn validate_overlaps(included: &[&Annotation], issues: &mut Vec<Issue>) {
    let mut by_slug: BTreeMap<&str, Vec<&Annotation>> = BTreeMap::new();
    for a in included {
        by_slug.entry(a.topic.slug.as_str()).or_default().push(a);
    }
    for (slug, mut group) in by_slug {
        group.sort_by_key(|a| (a.span_ms[0], a.span_ms[1]));
        let mut owner: Option<&Annotation> = None;
        let mut running_end = i64::MIN;
        let mut prev: Option<&Annotation> = None;
        for a in group {
            let collides = owner.filter(|_| a.span_ms[0] < running_end);
            if let Some(o) = collides {
                issues.push(Issue::error(
                    "topic_overlap",
                    format!("{slug} spans {}/{} overlap; merge or split them (one event per topic per scene, spec §7)", o.id, a.id),
                    Some(a.id.clone()),
                ));
            } else if let Some(p) = prev {
                let gap = a.span_ms[0] - p.span_ms[1];
                if gap < MERGE_GAP_MS && a.topic.tier == p.topic.tier {
                    issues.push(Issue::warning(
                        "merge_candidates",
                        format!(
                            "{slug} tier {} events {}/{} are {gap} ms apart; the spec merges same-topic, same-severity events less than ~10 s apart",
                            a.topic.tier, p.id, a.id
                        ),
                        Some(a.id.clone()),
                    ));
                }
            }
            if running_end < a.span_ms[1] {
                running_end = a.span_ms[1];
                owner = Some(a);
            }
            prev = Some(a);
        }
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
            state: State::Validated.as_str().to_string(),
            created_ms: 0,
            updated_ms: 0,
            reviewed_ms: None,
            created_by: "owner".to_string(),
            reviewed_by: None,
            tags: Vec::new(),
            extra: Default::default(),
        }
    }

    fn validate_file(f: &AnnotationsFile) -> Vec<Issue> {
        validate(f, IncludeUnvalidated::No, Some("en"), &RestrictedChecker::unverified())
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
        let issues = validate_file(&f);
        assert!(issues.iter().any(|i| i.code == "bad_span"));
        assert!(issues.iter().any(|i| i.code == "unknown_topic"));
        assert!(issues.iter().any(|i| i.code == "tier_range"));
        assert!(issues.iter().any(|i| i.code == "state"));
        assert!(issues.iter().any(|i| i.code == "modality"));
        assert!(issues.iter().any(|i| i.code == "description_too_long"));
    }

    #[test]
    fn a_corrupt_state_is_reported_not_dropped() {
        let mut f = AnnotationsFile::empty("en", 0);
        let mut a = ann("a", "language.profanity", 1_000, 2_000);
        a.description.insert("en".to_string(), Some("A factual description".to_string()));
        a.state = "bogus".to_string();
        f.annotations.push(a);
        let issues = validate_file(&f);
        let errors: Vec<&Issue> = issues.iter().filter(|i| i.severity == Severity::Error).collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, "state");
    }

    #[test]
    fn reports_every_overlap_against_the_running_end_and_allows_touching() {
        let mut f = AnnotationsFile::empty("en", 0);
        f.annotations.push(ann("a", "language.profanity", 0, 100));
        f.annotations.push(ann("b", "language.profanity", 10, 20));
        f.annotations.push(ann("c", "language.profanity", 30, 40));
        let issues = validate_file(&f);
        assert_eq!(issues.iter().filter(|i| i.code == "topic_overlap").count(), 2);
        f.annotations[1].span_ms = [100, 200];
        f.annotations[2].span_ms = [200, 300];
        assert!(!validate_file(&f).iter().any(|i| i.code == "topic_overlap"));
    }

    #[test]
    fn drafts_are_ignored_until_included_as_draft() {
        let mut f = AnnotationsFile::empty("en", 0);
        let mut a = ann("a", "language.profanity", 100, 200);
        a.state = State::Draft.as_str().to_string();
        a.description.insert("en".to_string(), Some("Swearing".to_string()));
        f.annotations.push(a);
        fn codes(issues: &[Issue]) -> Vec<&'static str> {
            issues.iter().map(|i| i.code).collect()
        }
        assert_eq!(
            codes(&validate_file(&f)),
            ["restricted_vocabulary_unverified"],
            "a draft is excluded by default; the only issue is the unverified-vocabulary warning"
        );
        let issues = validate(&f, IncludeUnvalidated::AsDraft, Some("en"), &RestrictedChecker::unverified());
        assert_eq!(codes(&issues), ["restricted_vocabulary_unverified"], "a valid draft adds no issue of its own");
    }
}
