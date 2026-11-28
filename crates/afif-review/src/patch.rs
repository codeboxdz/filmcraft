//! Build, check and apply annotation patches. This is the write path Warnwatch's `commands.rs`
//! uses (`annotation_create`, `annotation_update`, `annotation_delete`), with the same rules:
//! default state `draft`, default author `owner`, empty description filled from the topic label,
//! modality follows the topic until the human overrides it, and changing evidence sets
//! `evidence_changed`. An inverted span is refused.

use afif_model::annotations::{Annotation, AnnotationsFile, LocaleText, Modality, State, TopicValue};
use afif_taxonomy::{MAX_DESCRIPTION_CHARS, modality_prefill, tag_allowed};

use crate::template;
use serde::{Deserialize, Serialize};

use crate::{PatchError, Result};

/// A partial update. Empty strings / `None` mean "leave it alone", except `modality` when
/// `modality_override` is true (then it sets the modality).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnnotationPatch {
    /// The cut's locale. Warnwatch's F5 fills the description template in this locale only; the
    /// other locale stays pending translation. Defaults to `en` when absent.
    #[serde(default)]
    pub cut_locale: String,
    pub span_ms: Option<[i64; 2]>,
    pub slug: Option<String>,
    pub tier: Option<u8>,
    /// `Some(None)` clears the count; `None` leaves it alone.
    pub count: Option<Option<u32>>,
    pub description_en: Option<String>,
    pub description_fr: Option<String>,
    pub detail_en: Option<String>,
    pub detail_fr: Option<String>,
    pub state: Option<String>,
    pub modality: String,
    pub modality_override: bool,
    pub tags: Option<Vec<String>>,
    pub evidence: Option<Vec<String>>,
}

/// The effect of a write: the stored annotation, before and after.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WriteOutcome {
    pub before: Option<Annotation>,
    pub after: Option<Annotation>,
}

/// Validate and normalise a patch. Returns the normalised (trimmed) patch.
pub fn check_patch(patch: &AnnotationPatch) -> std::result::Result<AnnotationPatch, PatchError> {
    let mut p = patch.clone();
    if let Some([s, e]) = p.span_ms
        && e <= s
    {
        return Err(PatchError::BadSpan { start: s, end: e });
    }
    if let Some(slug) = &p.slug {
        let slug = slug.trim().to_string();
        if !afif_taxonomy::exists(&slug) {
            return Err(PatchError::UnknownTopic(slug));
        }
        p.slug = Some(slug);
    }
    if let Some(tier) = p.tier
        && !(1..=4).contains(&tier)
    {
        return Err(PatchError::BadTier(tier));
    }
    for (loc, text) in [("en", &p.description_en), ("fr", &p.description_fr)] {
        if let Some(t) = text {
            let len = t.chars().count();
            if len > MAX_DESCRIPTION_CHARS {
                return Err(PatchError::DescriptionTooLong { locale: loc.to_string(), len });
            }
        }
    }
    if let Some(state) = &p.state {
        let state = state.trim().to_string();
        if State::parse(&state).is_none() {
            return Err(PatchError::BadState(state));
        }
        p.state = Some(state);
    }
    if p.modality_override {
        let m = p.modality.trim().to_string();
        if Modality::parse(&m).is_none() {
            return Err(PatchError::BadModality(m));
        }
        p.modality = m;
    }
    // tags are validated against the slug at apply time (the slug may come from the patch or the
    // existing annotation); we still reject obviously bad locales/fields here via check_patch's
    // contract. Tag validation happens in apply_* where the slug is known.
    Ok(p)
}

fn check_tags(tags: &[String], slug: &str) -> std::result::Result<(), PatchError> {
    for t in tags {
        let t = t.trim();
        if !tag_allowed(slug, t) {
            return Err(PatchError::BadTag { tag: t.to_string(), slug: slug.to_string() });
        }
    }
    Ok(())
}

fn set_locale_text(map: &mut LocaleText, locale: &str, value: &str) {
    // Warnwatch keeps the key present (Some) even when empty, so a translation stays "pending"
    // only when absent/null; we store Some(trimmed) to match its shape.
    map.insert(locale.to_string(), Some(value.to_string()));
}

/// Build a fresh annotation. `id` and `cut` are filled by the caller.
#[must_use]
pub fn build_annotation(patch: &AnnotationPatch, id: String, cut: String, now_ms: i64) -> Annotation {
    let slug = patch.slug.clone().unwrap_or_default();
    let mut description = LocaleText::new();
    if let Some(en) = &patch.description_en {
        set_locale_text(&mut description, "en", en);
    }
    if let Some(fr) = &patch.description_fr {
        set_locale_text(&mut description, "fr", fr);
    }
    let cut_locale = if patch.cut_locale.trim().is_empty() { "en" } else { patch.cut_locale.trim() };
    template::fill_new(&mut description, &slug, cut_locale);

    let mut detail = LocaleText::new();
    if let Some(en) = &patch.detail_en {
        set_locale_text(&mut detail, "en", en);
    }
    if let Some(fr) = &patch.detail_fr {
        set_locale_text(&mut detail, "fr", fr);
    }

    let modality = if patch.modality_override { patch.modality.clone() } else { modality_prefill(&slug).to_string() };
    let state = patch.state.clone().unwrap_or_else(|| State::Draft.as_str().to_string());
    let span_ms = patch.span_ms.unwrap_or([0, 1]);
    Annotation {
        id,
        cut,
        span_ms,
        global: false,
        topic: TopicValue { slug, tier: patch.tier.unwrap_or(1), count: patch.count.unwrap_or(None) },
        evidence: patch.evidence.clone().unwrap_or_default(),
        evidence_changed: false,
        description,
        detail,
        counterpart: None,
        modality,
        modality_override: patch.modality_override,
        state,
        created_ms: now_ms,
        updated_ms: now_ms,
        reviewed_ms: None,
        created_by: afif_model::annotations::DEFAULT_AUTHOR.to_string(),
        reviewed_by: None,
        tags: patch.tags.clone().unwrap_or_default(),
        extra: Default::default(),
    }
}

/// Apply a patch over an existing annotation. Returns the new value (the original is not mutated).
pub fn apply_patch(before: &Annotation, patch: &AnnotationPatch, now_ms: i64) -> std::result::Result<Annotation, PatchError> {
    let mut a = before.clone();
    if let Some(span) = patch.span_ms {
        a.span_ms = span;
    }
    let old_slug = a.topic.slug.clone();
    if let Some(slug) = &patch.slug
        && slug != &old_slug
    {
        let cut_locale = if patch.cut_locale.trim().is_empty() { "en" } else { patch.cut_locale.trim() };
        template::apply_topic(&mut a.description, Some(&old_slug), slug, cut_locale);
        a.topic.slug = slug.clone();
        if !a.modality_override {
            a.modality = modality_prefill(slug).to_string();
        }
    }
    if let Some(tier) = patch.tier {
        a.topic.tier = tier;
    }
    if let Some(count) = &patch.count {
        a.topic.count = *count;
    }
    if let Some(en) = &patch.description_en {
        set_locale_text(&mut a.description, "en", en);
    }
    if let Some(fr) = &patch.description_fr {
        set_locale_text(&mut a.description, "fr", fr);
    }
    if let Some(en) = &patch.detail_en {
        set_locale_text(&mut a.detail, "en", en);
    }
    if let Some(fr) = &patch.detail_fr {
        set_locale_text(&mut a.detail, "fr", fr);
    }
    if let Some(state) = &patch.state {
        a.state = state.clone();
    }
    if patch.modality_override {
        a.modality = patch.modality.clone();
        a.modality_override = true;
    }
    if let Some(tags) = &patch.tags {
        check_tags(tags, &a.topic.slug)?;
        a.tags = tags.clone();
    }
    if let Some(evidence) = &patch.evidence
        && &a.evidence != evidence
    {
        a.evidence = evidence.clone();
        a.evidence_changed = true;
    }
    a.updated_ms = now_ms;
    Ok(a)
}

/// Create an annotation, append it, and return the outcome. The caller supplies the id and writes
/// the file and history.
pub fn create(file: &mut AnnotationsFile, patch: &AnnotationPatch, id: String, now_ms: i64) -> Result<WriteOutcome> {
    let p = check_patch(patch)?;
    let slug = p.slug.clone().unwrap_or_default();
    if !afif_taxonomy::exists(&slug) {
        return Err(PatchError::UnknownTopic(slug).into());
    }
    if let Some(tags) = &p.tags {
        check_tags(tags, &slug).map_err(crate::ReviewError::Patch)?;
    }
    if p.span_ms.is_none() {
        return Err(PatchError::BadSpan { start: 0, end: 0 }.into());
    }
    let ann = build_annotation(&p, id, file.cut.clone(), now_ms);
    file.annotations.push(ann.clone());
    file.updated_ms = now_ms;
    Ok(WriteOutcome { before: None, after: Some(ann) })
}

/// Update an annotation in place.
pub fn update(file: &mut AnnotationsFile, id: &str, patch: &AnnotationPatch, now_ms: i64) -> Result<WriteOutcome> {
    let p = check_patch(patch)?;
    let Some(idx) = file.annotations.iter().position(|a| a.id == id) else {
        return Err(PatchError::NotFound(id.to_string()).into());
    };
    let Some(before) = file.annotations.get(idx).cloned() else {
        return Err(PatchError::NotFound(id.to_string()).into());
    };
    let after = apply_patch(&before, &p, now_ms).map_err(crate::ReviewError::Patch)?;
    // validate tags against the final slug (apply_patch also checks when tags are present)
    if let Some(tags) = &p.tags {
        check_tags(tags, &after.topic.slug).map_err(crate::ReviewError::Patch)?;
    }
    let Some(slot) = file.annotations.get_mut(idx) else {
        return Err(PatchError::NotFound(id.to_string()).into());
    };
    *slot = after.clone();
    file.updated_ms = now_ms;
    Ok(WriteOutcome { before: Some(before), after: Some(after) })
}

/// Delete an annotation by id.
pub fn delete(file: &mut AnnotationsFile, id: &str, now_ms: i64) -> Result<WriteOutcome> {
    let idx = file.annotations.iter().position(|a| a.id == id).ok_or_else(|| PatchError::NotFound(id.to_string()))?;
    let before = file.annotations.remove(idx);
    file.updated_ms = now_ms;
    Ok(WriteOutcome { before: Some(before), after: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> AnnotationsFile {
        AnnotationsFile::empty("en", 0)
    }

    fn base_patch() -> AnnotationPatch {
        AnnotationPatch {
            span_ms: Some([1000, 2000]),
            slug: Some("language.profanity".to_string()),
            tier: Some(1),
            count: Some(Some(1)),
            ..AnnotationPatch::default()
        }
    }

    #[test]
    fn create_fills_defaults_and_description_template() {
        let mut f = empty();
        let out = create(&mut f, &base_patch(), "ann_1".to_string(), 10).unwrap();
        let a = out.after.unwrap();
        assert_eq!(a.state, "draft");
        assert_eq!(a.created_by, "owner");
        assert_eq!(a.modality, "audio");
        assert!(!a.modality_override);
        // F5: only the cut locale is prefilled; the other stays pending translation.
        assert_eq!(a.description.get("en").and_then(|v| v.as_deref()), Some("Swearing and strong language"));
        assert!(a.description.get("fr").and_then(|v| v.as_deref()).is_none_or(str::is_empty));
        assert_eq!(f.annotations.len(), 1);
    }

    #[test]
    fn create_refuses_bad_input() {
        let mut f = empty();
        let mut p = base_patch();
        p.span_ms = Some([2000, 1000]);
        assert!(matches!(create(&mut f, &p, "a".into(), 0).unwrap_err(), crate::ReviewError::Patch(PatchError::BadSpan { start: 2000, end: 1000 })));
        p.span_ms = Some([0, 1]);
        p.slug = Some("nope.nope".into());
        assert!(matches!(create(&mut f, &p, "a".into(), 0).unwrap_err(), crate::ReviewError::Patch(PatchError::UnknownTopic(ref s)) if s == "nope.nope"));
        p.slug = Some("language.profanity".into());
        p.tier = Some(9);
        assert!(matches!(create(&mut f, &p, "a".into(), 0).unwrap_err(), crate::ReviewError::Patch(PatchError::BadTier(9))));
    }

    #[test]
    fn update_changes_evidence_and_modality() {
        let mut f = empty();
        let id = "ann_1".to_string();
        create(&mut f, &base_patch(), id.clone(), 1).unwrap();
        let p = AnnotationPatch { evidence: Some(vec!["hit:hit_a".to_string()]), ..AnnotationPatch::default() };
        let out = update(&mut f, &id, &p, 2).unwrap();
        let a = out.after.unwrap();
        assert!(a.evidence_changed);
        assert_eq!(a.evidence, vec!["hit:hit_a"]);

        let p2 = AnnotationPatch { modality_override: true, modality: "both".to_string(), ..AnnotationPatch::default() };
        let out2 = update(&mut f, &id, &p2, 3).unwrap();
        let a2 = out2.after.unwrap();
        assert!(a2.modality_override);
        assert_eq!(a2.modality, "both");
    }

    #[test]
    fn changing_topic_updates_template_and_modality_unless_overridden() {
        let mut f = empty();
        let id = "ann_1".to_string();
        create(&mut f, &base_patch(), id.clone(), 1).unwrap();
        let p = AnnotationPatch { slug: Some("sex.kissing_romance".to_string()), ..AnnotationPatch::default() };
        let a = update(&mut f, &id, &p, 2).unwrap().after.unwrap();
        assert_eq!(a.topic.slug, "sex.kissing_romance");
        assert_eq!(a.modality, "visual"); // prefill, not overridden
        assert_eq!(a.description.get("en").and_then(|v| v.as_deref()), Some("Kissing, romantic touching"));

        // overridden modality stays
        let mut f2 = empty();
        create(&mut f2, &base_patch(), id.clone(), 1).unwrap();
        let over = AnnotationPatch { modality_override: true, modality: "both".to_string(), ..AnnotationPatch::default() };
        update(&mut f2, &id, &over, 2).unwrap();
        let move_slug = AnnotationPatch { slug: Some("sex.kissing_romance".to_string()), ..AnnotationPatch::default() };
        let a2 = update(&mut f2, &id, &move_slug, 3).unwrap().after.unwrap();
        assert_eq!(a2.modality, "both");
    }

    #[test]
    fn tags_are_validated_against_the_final_slug() {
        let mut f = empty();
        let id = "ann_1".to_string();
        let mut p = base_patch();
        p.slug = Some("themes.animal_harm".to_string());
        p.tags = Some(vec!["dog".to_string(), "child".to_string()]);
        create(&mut f, &p, id.clone(), 1).unwrap();
        let bad = AnnotationPatch { tags: Some(vec!["breasts".to_string()]), ..AnnotationPatch::default() };
        let err = update(&mut f, &id, &bad, 2).unwrap_err();
        assert!(matches!(err, crate::ReviewError::Patch(PatchError::BadTag { ref tag, ref slug }) if tag == "breasts" && slug == "themes.animal_harm"));
    }

    #[test]
    fn delete_removes_the_annotation() {
        let mut f = empty();
        create(&mut f, &base_patch(), "ann_1".into(), 1).unwrap();
        let out = delete(&mut f, "ann_1", 2).unwrap();
        assert!(out.after.is_none());
        assert!(f.annotations.is_empty());
        assert!(matches!(delete(&mut f, "ann_1", 3).unwrap_err(), crate::ReviewError::Patch(PatchError::NotFound(ref id)) if id == "ann_1"));
    }
}
