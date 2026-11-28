//! Description templates ("name the topic"), ported from Warnwatch's `description.ts`.
//!
//! The template is the topic's label in a locale: factual, spoiler-free, never spells out a slur,
//! and it fits the export cap. A human-written description is never overwritten by a template.

use afif_model::annotations::LocaleText;

/// The description a slug implies in `locale`: its label, or empty when unknown.
#[must_use]
pub fn description_for(slug: &str, locale: &str) -> String {
    afif_taxonomy::description_template(slug, locale).unwrap_or_default()
}

/// Fill `desc[locale]` from the topic template when it is still the old template or empty. A
/// hand-written description is left alone. This is the "move to another topic and let the
/// description follow it" rule from Warnwatch's `applyTopic`.
pub fn apply_topic(desc: &mut LocaleText, old_slug: Option<&str>, new_slug: &str, locale: &str) {
    let next = description_for(new_slug, locale);
    let cur = desc.get(locale).and_then(|v| v.as_deref()).unwrap_or("").trim();
    let is_old_template = old_slug.is_some_and(|old| cur == description_for(old, locale));
    if cur.is_empty() || is_old_template {
        desc.insert(locale.to_string(), Some(next));
    }
}

/// Ensure a new annotation has a description for its cut locale.
pub fn fill_new(desc: &mut LocaleText, slug: &str, locale: &str) {
    let cur = desc.get(locale).and_then(|v| v.as_deref()).unwrap_or("").trim();
    if cur.is_empty() {
        desc.insert(locale.to_string(), Some(description_for(slug, locale)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(en: &str, fr: Option<&str>) -> LocaleText {
        let mut m = LocaleText::new();
        m.insert("en".to_string(), Some(en.to_string()));
        m.insert("fr".to_string(), fr.map(str::to_string));
        m
    }

    #[test]
    fn the_template_is_the_label_and_fits_the_cap() {
        let en = description_for("language.profanity", "en");
        let fr = description_for("language.profanity", "fr");
        assert_eq!(en, "Swearing and strong language");
        assert_eq!(fr, "Jurons et langage grossier");
        assert!(en.chars().count() <= afif_taxonomy::MAX_DESCRIPTION_CHARS);
        assert_eq!(description_for("nope.nope", "en"), "");
    }

    #[test]
    fn changing_topic_updates_a_template_but_not_a_hand_written_description() {
        let mut desc = text("Swearing and strong language", Some(""));
        apply_topic(&mut desc, Some("language.profanity"), "sex.kissing_romance", "en");
        assert_eq!(desc.get("en").and_then(|v| v.as_deref()), Some("Kissing, romantic touching"));
        assert_eq!(desc.get("fr").and_then(|v| v.as_deref()), Some(""));

        let mut hand = text("Dad says it in anger, twice.", Some(""));
        apply_topic(&mut hand, Some("language.profanity"), "sex.kissing_romance", "en");
        assert_eq!(hand.get("en").and_then(|v| v.as_deref()), Some("Dad says it in anger, twice."));
    }

    #[test]
    fn an_empty_description_is_filled_for_the_new_annotation() {
        let mut desc = LocaleText::new();
        fill_new(&mut desc, "language.profanity", "fr");
        assert_eq!(desc.get("fr").and_then(|v| v.as_deref()), Some("Jurons et langage grossier"));
        // never overwrite a real description
        fill_new(&mut desc, "sex.kissing_romance", "fr");
        assert_eq!(desc.get("fr").and_then(|v| v.as_deref()), Some("Jurons et langage grossier"));
    }
}
