//! L0: the closed taxonomy: 8 categories, 43 topics, EN + FR labels, the closed tag list.
//!
//! Ported from Warnwatch's `src-tauri/src/taxonomy.rs` (CCS v0.2 spec §3, §5, §10, §12). IDs are
//! never deleted or reused, only deprecated, and only the project owner changes this table. The
//! data is `static`, so the topic count is checked by the compiler (`[Topic; 43]`) as well as by a
//! test, and nothing here allocates unless a caller asks for an owned `String`.
//!
//! Not ported here: `restricted_patterns` (it reads a word-list JSON value, so it belongs with the
//! word-list code in `afif-library`), and the unused `values` field of `TagSpec` (every tag is
//! boolean today). See `docs/decisions.md`.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

/// The taxonomy version written into exports.
pub const TAXONOMY_VERSION: &str = "0.2";
/// The rubric version written into exports.
pub const RUBRIC_VERSION: &str = "0.2";
/// The export cap on `description` (spec §6: up to 140 characters; characters, not bytes).
pub const MAX_DESCRIPTION_CHARS: usize = 140;

/// The content locales the translation table covers (spec: EN first, FR as first-class).
pub const LOCALES: [&str; 2] = ["en", "fr"];

/// The category ids in the fixed taxonomy order (the Studio's topic lanes follow this order).
pub const CATEGORIES: [&str; 8] = ["sex", "violence", "language", "substances", "scary", "themes", "sensory", "culture"];

/// One topic of the taxonomy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Topic {
    /// `"category.topic"`, language-neutral and permanent.
    pub slug: &'static str,
    /// The category id (the part of `slug` before the dot).
    pub category: &'static str,
    /// The EN label (the fallback locale).
    pub label_en: &'static str,
    /// The FR label.
    pub label_fr: &'static str,
    /// In the launch scope (spec §12).
    pub v1: bool,
    /// Fed by the pipeline today (the `language.*` topics).
    pub automated: bool,
}

impl Topic {
    /// The display label in `locale` (exact match on `"en"` / `"fr"`); any other locale gets EN.
    #[must_use]
    pub fn label(&self, locale: &str) -> &'static str {
        if locale == "fr" { self.label_fr } else { self.label_en }
    }
}

const fn topic(slug: &'static str, category: &'static str, label_en: &'static str, label_fr: &'static str, v1: bool, automated: bool) -> Topic {
    Topic { slug, category, label_en, label_fr, v1, automated }
}

static TOPICS: [Topic; 43] = [
    // sex
    topic("sex.kissing_romance", "sex", "Kissing, romantic touching", "Bisous, contacts romantiques", true, false),
    topic("sex.innuendo", "sex", "Sexual jokes, references, suggestive dialogue", "Blagues à caractère sexuel, références, dialogues suggestifs", true, false),
    topic("sex.revealing_attire", "sex", "Revealing or suggestive clothing", "Vêtements révélateurs ou suggestifs", true, false),
    topic(
        "sex.sexualized_imagery",
        "sex",
        "Suggestive dancing, posing or camera framing",
        "Danse suggestive, poses ou cadrage de caméra suggestif",
        true,
        false,
    ),
    topic("sex.nudity", "sex", "Exposed breasts, buttocks or genitals", "Seins, fesses ou génitaux exposés", true, false),
    topic("sex.sexual_activity", "sex", "Sex scenes, sexual touching, masturbation", "Scènes de sexe, contacts sexuels, masturbation", true, false),
    topic("sex.sex_work", "sex", "Prostitution, strip clubs, pornography", "Prostitution, cabarets de strip-tease, pornographie", true, false),
    // violence
    topic("violence.fighting", "violence", "Fistfights, slapstick, hand-to-hand combat", "Coups de poing, slapstick, combat à mains nues", true, false),
    topic(
        "violence.armed_combat",
        "violence",
        "Gunfights, battles, explosions, weapon use",
        "Tirs de pistolets, batailles, explosions, usage d'armes",
        true,
        false,
    ),
    topic("violence.killing", "violence", "On-screen killing or death by violence (people)", "Meurtre à l'écran ou mort par violence (personnes)", true, false),
    topic("violence.blood_gore", "violence", "Blood, wounds, corpses, mutilation", "Sang, blessures, cadavres, mutilation", true, false),
    topic("violence.torture_cruelty", "violence", "Torture, sadism, prolonged cruelty", "Torture, sadisme, cruauté prolongée", true, false),
    // language
    topic("language.profanity", "language", "Swearing and strong language", "Jurons et langage grossier", true, true),
    topic("language.blasphemy", "language", "Religious oaths and profanity", "Serments religieux et jurons", true, true),
    topic("language.slurs_hate", "language", "Slurs and hate speech", "Propos injurieux et discours de haine", true, true),
    topic("language.crude_humor", "language", "Potty humor, vulgar gestures", "Humour scatologique, gestes grossiers", true, true),
    // substances
    topic("substances.alcohol", "substances", "Drinking, drunkenness", "Alcool, ivresse", true, false),
    topic("substances.smoking_vaping", "substances", "Tobacco, e-cigarettes", "Tabac, cigarettes électroniques", true, false),
    topic("substances.drug_use", "substances", "Illegal drugs, misuse of medication", "Drogues illicites, usage détourné de médicaments", true, false),
    // scary
    topic("scary.jump_scares", "scary", "Sudden scares", "Peurs soudaines", true, false),
    // NOTE: the FR label below has the typo "horrorreur" (from Warnwatch). Kept verbatim: labels are owner-controlled. See docs/decisions.md.
    topic(
        "scary.horror_imagery",
        "scary",
        "Monsters, ghosts, creepy or disturbing imagery, body horror",
        "Monstres, fantômes, images dérangeantes ou horrifiques, horrorreur corporelle",
        true,
        false,
    ),
    topic(
        "scary.suspense_peril",
        "scary",
        "Tension, chases, disasters, hostage situations, danger",
        "Tension, courses-poursuites, catastrophes, prises d'otage, danger",
        true,
        false,
    ),
    topic("scary.phobia_trigger", "scary", "Common phobias", "Phobies courantes", true, false),
    // themes (v1 subset per §12)
    topic("themes.sexual_assault", "themes", "Rape, sexual abuse, harassment, grooming", "Viol, abus sexuel, harcèlement, séduction de mineurs", true, false),
    topic(
        "themes.abuse",
        "themes",
        "Domestic, child and emotional abuse, bullying",
        "Violences domestiques, maltraitance d'enfant, abus émotionnels, harcèlement scolaire",
        true,
        false,
    ),
    topic("themes.suicide_self_harm", "themes", "Suicide, attempts, self-harm", "Suicide, tentatives, automutilation", true, false),
    topic("themes.death_grief", "themes", "Death of a loved one, terminal illness, bereavement", "Décès d'un proche, maladie terminale, deuil", true, false),
    topic("themes.animal_harm", "themes", "Animal death, injury or cruelty", "Mort, blessure ou cruauté envers un animal", true, false),
    topic("themes.eating_disorders", "themes", "Eating disorders, body shaming", "Troubles alimentaires, humiliation liée au physique", false, false),
    topic("themes.mental_health", "themes", "Mental illness, trauma, institutionalization", "Maladie mentale, traumatisme, internement", false, false),
    topic("themes.addiction", "themes", "Substance addiction, overdose", "Dépendance aux substances, overdose", false, false),
    topic(
        "themes.reproductive_health",
        "themes",
        "Miscarriage, abortion, infertility, childbirth complications",
        "Fausse couche, avortement, infertilité, complications de l'accouchement",
        false,
        false,
    ),
    topic("themes.war_terror", "themes", "War, terrorism, mass shootings, genocide", "Guerre, terrorisme, massacres, génocide", false, false),
    topic(
        "themes.discrimination",
        "themes",
        "Racism, sexism, homophobia and other bigotry shown as a theme",
        "Racisme, sexisme, homophobie et autres discriminations abordées comme thème",
        false,
        false,
    ),
    // sensory (v1: flashing_lights only per §12)
    topic(
        "sensory.flashing_lights",
        "sensory",
        "Strobing or flashing (photosensitivity risk)",
        "Stroboscopie ou clignotements (risque de photosensibilité)",
        true,
        false,
    ),
    topic("sensory.loud_noise", "sensory", "Sudden loud sounds, screaming", "Bruits soudains, cris", false, false),
    topic(
        "sensory.motion",
        "sensory",
        "Shaky camera, spinning, vertigo-inducing movement",
        "Caméra tremblée, rotation, mouvements provoquant le vertige",
        false,
        false,
    ),
    topic("sensory.gross_out", "sensory", "Vomit, bodily fluids, decay", "Vomissures, fluides corporels, décomposition", false, false),
    // culture
    topic(
        "culture.religion_criticism",
        "culture",
        "Criticism, mockery or negative portrayal of a religion",
        "Critique, moquerie ou représentation négative d'une religion",
        true,
        false,
    ),
    topic(
        "culture.religion_content",
        "culture",
        "Religious practice, symbols, preaching, depiction of religious figures",
        "Pratiques religieuses, symboles, prédications, représentation de figures religieuses",
        true,
        false,
    ),
    topic("culture.occult_magic", "culture", "Witchcraft, spells, séances, Satanism", "Sorcellerie, sorts, séances, satanisme", true, false),
    topic("culture.lgbtq", "culture", "LGBTQ+ characters, relationships or themes", "Personnages, relations ou thèmes LGBTQ+", true, false),
    topic("culture.gambling", "culture", "Gambling", "Jeux d'argent", true, false),
];

/// All topics, in the fixed taxonomy order (grouped by [`CATEGORIES`]).
#[must_use]
pub fn topics() -> &'static [Topic] {
    &TOPICS
}

/// The topic with this slug.
#[must_use]
pub fn find(slug: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.slug == slug)
}

/// Is `slug` a topic of the taxonomy?
#[must_use]
pub fn exists(slug: &str) -> bool {
    find(slug).is_some()
}

/// The position of a topic in the fixed order (the Studio lane index). `None` for an unknown slug.
#[must_use]
pub fn lane_index(slug: &str) -> Option<usize> {
    TOPICS.iter().position(|t| t.slug == slug)
}

/// The display label of a topic in a locale. An unknown locale falls back to EN; an unknown slug is `None`.
#[must_use]
pub fn label_for(slug: &str, locale: &str) -> Option<&'static str> {
    find(slug).map(|t| t.label(locale))
}

/// The description template for a topic in a locale: its display label ("name the topic", owner
/// decision 2026-11-11). Factual and spoiler-free by construction, never spells out a slur, capped
/// at [`MAX_DESCRIPTION_CHARS`] characters.
#[must_use]
pub fn description_template(slug: &str, locale: &str) -> Option<String> {
    label_for(slug, locale).map(|l| l.chars().take(MAX_DESCRIPTION_CHARS).collect())
}

/// Spec §6 modality pre-fill per subject family (decided 2026-11-09): `"audio"` or `"visual"`.
/// An unknown slug gets `"audio"`, like Warnwatch.
#[must_use]
pub fn modality_prefill(slug: &str) -> &'static str {
    match category_of(slug) {
        "sex" | "violence" | "substances" | "scary" | "sensory" => "visual",
        _ => "audio",
    }
}

/// Map a pipeline hit-group `category` (`"profanity"`, `"slurs_hate"`, ...) to the spec slug. `None`
/// for everything that is not a language category (the other boundary rules are human work).
#[must_use]
pub fn slug_for_hit_category(category: &str) -> Option<&'static str> {
    match category.to_ascii_lowercase().as_str() {
        "profanity" => Some("language.profanity"),
        "blasphemy" => Some("language.blasphemy"),
        "slurs_hate" | "slurs" | "hate" => Some("language.slurs_hate"),
        "crude_humor" | "crude" => Some("language.crude_humor"),
        _ => None,
    }
}

fn category_of(slug: &str) -> &str {
    slug.split('.').next().unwrap_or("")
}

/// A tag of the closed §5 vocabulary and where it applies. Entries in `topics` are topic slugs or
/// whole category ids; an empty list means any topic. Tag names are not unique (`other` appears for
/// animal harm and for religion), so look up by name *and* topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TagSpec {
    /// The tag name as stored on an annotation.
    pub name: &'static str,
    /// Topic slugs or category ids the tag is allowed on; empty = any.
    pub topics: &'static [&'static str],
}

impl TagSpec {
    /// Does this tag apply to `slug`?
    #[must_use]
    pub fn applies_to(&self, slug: &str) -> bool {
        let category = category_of(slug);
        self.topics.is_empty() || self.topics.iter().any(|t| *t == slug || *t == category)
    }
}

const fn tag(name: &'static str, topics: &'static [&'static str]) -> TagSpec {
    TagSpec { name, topics }
}

const STYLE_CATS: &[&str] = &["violence", "scary", "sex"];
const NUDITY: &[&str] = &["sex.nudity"];
const NUDITY_ACT: &[&str] = &["sex.nudity", "sex.sexual_activity"];
const ATTIRE: &[&str] = &["sex.revealing_attire"];
const VIOLENCE: &[&str] = &["violence"];
const DRUGS: &[&str] = &["substances.drug_use"];
const ANIMAL: &[&str] = &["themes.animal_harm"];
const PHOBIA: &[&str] = &["scary.phobia_trigger"];
const DEATH: &[&str] = &["themes.death_grief"];
const RELIGION: &[&str] = &["culture.religion_criticism", "culture.religion_content"];

static TAGS: [TagSpec; 47] = [
    tag("child", &[]),
    tag("animal", &[]),
    tag("realistic", STYLE_CATS),
    tag("stylized", STYLE_CATS),
    tag("comedic", STYLE_CATS),
    tag("sexual", NUDITY),
    tag("non_sexual", NUDITY),
    tag("breasts", NUDITY_ACT),
    tag("buttocks", NUDITY_ACT),
    tag("genitals", NUDITY_ACT),
    tag("shirtless", ATTIRE),
    tag("swimwear", ATTIRE),
    tag("lingerie", ATTIRE),
    tag("short_clothing", ATTIRE),
    tag("shirt_only", ATTIRE),
    tag("firearm", VIOLENCE),
    tag("knife", VIOLENCE),
    tag("blunt", VIOLENCE),
    tag("explosion", VIOLENCE),
    tag("cannabis", DRUGS),
    tag("hard_drugs", DRUGS),
    tag("prescription_misuse", DRUGS),
    tag("dealing", DRUGS),
    tag("dog", ANIMAL),
    tag("cat", ANIMAL),
    tag("horse", ANIMAL),
    tag("other", ANIMAL),
    tag("spiders", PHOBIA),
    tag("snakes", PHOBIA),
    tag("insects", PHOBIA),
    tag("rats", PHOBIA),
    tag("sharks", PHOBIA),
    tag("clowns", PHOBIA),
    tag("heights", PHOBIA),
    tag("enclosed_spaces", PHOBIA),
    tag("drowning", PHOBIA),
    tag("needles", PHOBIA),
    tag("surgery", PHOBIA),
    tag("child_death", DEATH),
    tag("parent_death", DEATH),
    tag("terminal_illness", DEATH),
    tag("islam", RELIGION),
    tag("christianity", RELIGION),
    tag("judaism", RELIGION),
    tag("hinduism", RELIGION),
    tag("buddhism", RELIGION),
    tag("other", RELIGION),
];

/// The whole closed tag list.
#[must_use]
pub fn tags() -> &'static [TagSpec] {
    &TAGS
}

/// The tag names allowed on `slug`, in list order, without duplicates.
#[must_use]
pub fn tags_for(slug: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for t in TAGS.iter().filter(|t| t.applies_to(slug)) {
        if !out.contains(&t.name) {
            out.push(t.name);
        }
    }
    out
}

/// Is `tag` a valid tag for `slug`? Validation is by name only (values per tag family are a later UI feature).
#[must_use]
pub fn tag_allowed(slug: &str, tag: &str) -> bool {
    TAGS.iter().any(|t| t.name == tag && t.applies_to(slug))
}

#[cfg(test)]
mod tests {
    use super::{
        CATEGORIES, LOCALES, MAX_DESCRIPTION_CHARS, description_template, exists, find, label_for, lane_index, modality_prefill, slug_for_hit_category,
        tag_allowed, tags, tags_for, topics,
    };
    use std::collections::BTreeSet;

    // Ported from Warnwatch src-tauri/src/taxonomy.rs tests, plus guards for the static tables.

    /// Spec §3: 43 topics, 8 categories. A guard against a lost row when the table is edited.
    #[test]
    fn the_taxonomy_has_all_43_topics() {
        let ts = topics();
        assert_eq!(ts.len(), 43, "spec §3 lists 43 topics");
        let cats: BTreeSet<&str> = ts.iter().map(|t| t.category).collect();
        assert_eq!(cats.len(), 8, "spec §3 lists 8 categories: {cats:?}");
        assert_eq!(cats, CATEGORIES.iter().copied().collect::<BTreeSet<_>>());
    }

    #[test]
    fn slugs_are_unique_and_match_their_category() {
        let mut seen = BTreeSet::new();
        for t in topics() {
            assert!(seen.insert(t.slug), "duplicate slug {}", t.slug);
            assert_eq!(t.slug.split('.').next(), Some(t.category), "{}", t.slug);
            assert!(t.slug.split('.').nth(1).is_some_and(|s| !s.is_empty()), "{}", t.slug);
        }
    }

    /// The lanes follow the fixed order: categories appear in `CATEGORIES` order, each contiguous.
    #[test]
    fn topics_are_grouped_in_category_order() {
        let mut order: Vec<&str> = Vec::new();
        for t in topics() {
            if order.last() != Some(&t.category) {
                assert!(!order.contains(&t.category), "{} is not contiguous", t.category);
                order.push(t.category);
            }
        }
        assert_eq!(order, CATEGORIES.to_vec());
        assert_eq!(lane_index("sex.kissing_romance"), Some(0));
        assert_eq!(lane_index("culture.gambling"), Some(42));
        assert_eq!(lane_index("nope.nope"), None);
    }

    /// Spec §12 launch scope: 34 of the 43 topics; only `language.*` is automated.
    #[test]
    fn launch_scope_and_automation_flags() {
        assert_eq!(topics().iter().filter(|t| t.v1).count(), 34);
        for t in topics() {
            assert_eq!(t.automated, t.category == "language", "{}", t.slug);
        }
    }

    /// An empty FR label would silently produce an empty FR description and block the FR export.
    #[test]
    fn every_topic_has_a_label_in_every_locale() {
        for t in topics() {
            for loc in LOCALES {
                assert!(!t.label(loc).trim().is_empty(), "{}: empty {loc} label", t.slug);
            }
        }
    }

    /// A pasted English label would ship a wrong-locale description.
    #[test]
    fn the_fr_labels_are_translated() {
        for t in topics() {
            assert_ne!(t.label_en, t.label_fr, "{}: the FR label is still the EN one", t.slug);
        }
    }

    #[test]
    fn the_description_template_fits_the_export_cap() {
        for t in topics() {
            for loc in LOCALES {
                let d = description_template(t.slug, loc).unwrap_or_default();
                assert!(!d.is_empty(), "{}: empty {loc} description", t.slug);
                assert!(d.chars().count() <= MAX_DESCRIPTION_CHARS, "{}: the {loc} description is {} chars", t.slug, d.chars().count());
            }
        }
    }

    #[test]
    fn the_template_falls_back_to_english() {
        assert!(description_template("language.profanity", "de").is_some());
        assert_eq!(description_template("language.profanity", "de"), description_template("language.profanity", "en"));
        assert_ne!(description_template("language.profanity", "fr"), description_template("language.profanity", "en"));
        assert!(description_template("nope.nope", "en").is_none());
        assert_eq!(label_for("culture.gambling", "fr"), Some("Jeux d'argent"));
    }

    #[test]
    fn the_cap_counts_characters_not_bytes() {
        // every FR label has accents; the template must never cut inside a character (it would not compile to a String otherwise)
        for t in topics() {
            let d = description_template(t.slug, "fr").unwrap_or_default();
            assert_eq!(d, t.label_fr, "{}: no label is long enough to be cut", t.slug);
        }
    }

    #[test]
    fn modality_prefill_per_family() {
        assert_eq!(modality_prefill("language.profanity"), "audio");
        assert_eq!(modality_prefill("themes.abuse"), "audio");
        assert_eq!(modality_prefill("culture.lgbtq"), "audio");
        assert_eq!(modality_prefill("sex.nudity"), "visual");
        assert_eq!(modality_prefill("violence.killing"), "visual");
        assert_eq!(modality_prefill("substances.alcohol"), "visual");
        assert_eq!(modality_prefill("scary.jump_scares"), "visual");
        assert_eq!(modality_prefill("sensory.flashing_lights"), "visual");
        assert_eq!(modality_prefill("nope"), "audio");
        assert_eq!(modality_prefill(""), "audio");
    }

    #[test]
    fn hit_categories_map_to_language_topics() {
        assert_eq!(slug_for_hit_category("profanity"), Some("language.profanity"));
        assert_eq!(slug_for_hit_category("Profanity"), Some("language.profanity"));
        assert_eq!(slug_for_hit_category("blasphemy"), Some("language.blasphemy"));
        assert_eq!(slug_for_hit_category("slurs_hate"), Some("language.slurs_hate"));
        assert_eq!(slug_for_hit_category("slurs"), Some("language.slurs_hate"));
        assert_eq!(slug_for_hit_category("hate"), Some("language.slurs_hate"));
        assert_eq!(slug_for_hit_category("crude"), Some("language.crude_humor"));
        assert_eq!(slug_for_hit_category("crude_humor"), Some("language.crude_humor"));
        assert_eq!(slug_for_hit_category("violence"), None);
        assert_eq!(slug_for_hit_category(""), None);
        for c in ["profanity", "blasphemy", "slurs_hate", "crude_humor"] {
            assert!(slug_for_hit_category(c).is_some_and(exists), "{c}");
        }
    }

    #[test]
    fn every_tag_points_at_a_real_topic_or_category() {
        for ts in tags() {
            for t in ts.topics {
                assert!(exists(t) || CATEGORIES.contains(t), "tag {} points at unknown {t}", ts.name);
            }
        }
    }

    #[test]
    fn tags_are_scoped_to_their_topics() {
        assert!(tag_allowed("sex.nudity", "breasts"));
        assert!(tag_allowed("sex.sexual_activity", "breasts"));
        assert!(!tag_allowed("sex.kissing_romance", "breasts"));
        // a category entry covers every topic in it
        assert!(tag_allowed("violence.killing", "firearm"));
        assert!(tag_allowed("scary.jump_scares", "realistic"));
        assert!(!tag_allowed("language.profanity", "realistic"));
        // an empty topic list means any topic
        assert!(tag_allowed("language.profanity", "child"));
        assert!(tag_allowed("culture.gambling", "animal"));
        // `other` exists twice, with different scopes
        assert!(tag_allowed("themes.animal_harm", "other"));
        assert!(tag_allowed("culture.religion_content", "other"));
        assert!(!tag_allowed("scary.phobia_trigger", "other"));
        // closed list
        assert!(!tag_allowed("sex.nudity", "made_up"));
        assert!(!tag_allowed("nope.nope", "breasts"));
    }

    #[test]
    fn tags_for_lists_each_name_once() {
        let animal = tags_for("themes.animal_harm");
        assert!(animal.contains(&"other") && animal.contains(&"dog") && animal.contains(&"child"));
        assert!(!animal.contains(&"islam"));
        let mut sorted = animal.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), animal.len());
        assert!(find("themes.animal_harm").is_some());
    }

    /// The Warnwatch list has 47 tag rows (46 names: `other` appears twice). Guards the port against a lost row.
    #[test]
    fn the_tag_list_matches_warnwatch() {
        let distinct: BTreeSet<&str> = tags().iter().map(|t| t.name).collect();
        assert_eq!(tags().len(), 47);
        assert_eq!(distinct.len(), 46);
    }
}
