//! Overlap layout and validation, ported from Warnwatch's `overlap.ts`.
//!
//! A **lane** is a topic: the same topic is always the same lane, in taxonomy order, so lanes never
//! reshuffle when data changes. A **row** inside a lane is the rare case of two annotations of the
//! *same* topic overlapping, which is invalid and made visible by construction.
//!
//! Touching spans (`a.end == b.start`) do **not** overlap; spec §7 wants contiguous events of the
//! same topic. Same-topic overlap is reported as an export-blocking error; cross-topic overlap is
//! allowed (a scene can contain several topics).

use afif_model::annotations::Annotation;

/// The minimum an item needs to be laid out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// A stable id (the annotation id).
    pub id: String,
    /// The full topic slug (`category.topic`).
    pub slug: String,
    /// Start, milliseconds, inclusive-ish (a hostile value is treated as its raw number).
    pub start_ms: i64,
    /// End, milliseconds.
    pub end_ms: i64,
}

impl Span {
    /// Build a span from an annotation. An inverted span keeps its raw numbers; layout treats it as
    /// empty for overlap purposes, and the validator reports it separately.
    #[must_use]
    pub fn from_annotation(a: &Annotation) -> Self {
        Self { id: a.id.clone(), slug: a.topic.slug.clone(), start_ms: a.start_ms(), end_ms: a.end_ms() }
    }
}

/// One topic's lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    /// The topic slug.
    pub slug: String,
    /// The slug's category.
    pub category: String,
    /// Items in this lane, sorted by start.
    pub items: Vec<Span>,
    /// The sub-row of each item id (0 when there is no same-topic overlap).
    pub row_of: Vec<(String, usize)>,
    /// How many sub-rows the lane needs (1 in the normal case).
    pub row_count: usize,
}

impl Lane {
    /// The row for `id`, if present.
    #[must_use]
    pub fn row_of_id(&self, id: &str) -> Option<usize> {
        self.row_of.iter().find(|(i, _)| i == id).map(|(_, r)| *r)
    }
}

/// Do two spans overlap? Touching is not overlap, and an item never overlaps itself.
#[must_use]
pub fn overlaps(a: &Span, b: &Span) -> bool {
    if a.id == b.id {
        return false;
    }
    a.start_ms < b.end_ms && b.start_ms < a.end_ms
}

/// The items whose span strictly overlaps `id`.
#[must_use]
pub fn siblings_of<'a>(id: &str, items: &'a [Span]) -> Vec<&'a Span> {
    let Some(a) = items.iter().find(|x| x.id == id) else { return Vec::new() };
    items.iter().filter(|b| overlaps(a, b)).collect()
}

/// Greedy interval partitioning: the sub-row of each item inside one lane. Sorted by (start asc,
/// end desc, id). The row count is the maximum overlap depth; >1 means a same-topic overlap.
#[must_use]
pub fn pack_rows(items: &[Span]) -> (Vec<(String, usize)>, usize) {
    let mut sorted: Vec<&Span> = items.iter().collect();
    sorted.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then(b.end_ms.cmp(&a.end_ms)).then(a.id.cmp(&b.id)));
    let mut row_of: Vec<(String, usize)> = Vec::with_capacity(sorted.len());
    let mut row_ends: Vec<i64> = Vec::new();
    for it in sorted {
        let mut row = None;
        for (i, end) in row_ends.iter_mut().enumerate() {
            if *end <= it.start_ms {
                *end = it.end_ms;
                row = Some(i);
                break;
            }
        }
        let row = match row {
            Some(r) => r,
            None => {
                let r = row_ends.len();
                row_ends.push(it.end_ms);
                r
            }
        };
        row_of.push((it.id.clone(), row));
    }
    let row_count = row_ends.len();
    (row_of, row_count)
}

/// The lanes for `items`, one per topic present, in taxonomy order. A slug the taxonomy does not
/// know goes last, in alphabetical order, and never panics the layout.
#[must_use]
pub fn lanes_for(items: &[Span]) -> Vec<Lane> {
    let mut by_slug: std::collections::BTreeMap<&str, Vec<Span>> = std::collections::BTreeMap::new();
    for it in items {
        by_slug.entry(it.slug.as_str()).or_default().push(it.clone());
    }
    let mut slugs: Vec<String> = by_slug.keys().map(|s| (*s).to_string()).collect();
    slugs.sort_by(|a, b| {
        let ra = afif_taxonomy::lane_index(a);
        let rb = afif_taxonomy::lane_index(b);
        match (ra, rb) {
            (Some(ra), Some(rb)) => ra.cmp(&rb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.cmp(b),
        }
    });
    let mut lanes = Vec::with_capacity(slugs.len());
    for slug in slugs {
        let mut lane_items = by_slug.remove(slug.as_str()).unwrap_or_default();
        lane_items.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then(a.end_ms.cmp(&b.end_ms)).then(a.id.cmp(&b.id)));
        let (row_of, row_count) = pack_rows(&lane_items);
        let category = slug.split('.').next().unwrap_or(&slug).to_string();
        lanes.push(Lane { slug, category, items: lane_items, row_of, row_count });
    }
    lanes
}

/// The transitive closure of overlapping spans (the "scene"). Derived, never stored.
#[must_use]
pub fn clusters(items: &[Span]) -> Vec<Vec<Span>> {
    let mut sorted: Vec<Span> = items.to_vec();
    sorted.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then(a.end_ms.cmp(&b.end_ms)).then(a.id.cmp(&b.id)));
    let mut out: Vec<Vec<Span>> = Vec::new();
    let mut current: Vec<Span> = Vec::new();
    let mut end = i64::MIN;
    for it in sorted {
        if !current.is_empty() && it.start_ms < end {
            end = end.max(it.end_ms);
            current.push(it);
        } else {
            if !current.is_empty() {
                out.push(current);
            }
            end = it.end_ms;
            current = vec![it];
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// The cluster `id` belongs to, or an empty vector.
#[must_use]
pub fn cluster_of(id: &str, items: &[Span]) -> Vec<Span> {
    for c in clusters(items) {
        if c.iter().any(|x| x.id == id) {
            return c;
        }
    }
    Vec::new()
}

/// A same-topic overlap the export validator must report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlapError {
    /// The topic slug both annotations share.
    pub slug: String,
    /// The earlier (by start) annotation id.
    pub a: String,
    /// The later annotation id.
    pub b: String,
    /// The overlapping interval `[start, end)`.
    pub start_ms: i64,
    pub end_ms: i64,
}

/// Every same-topic overlap, reported once per overlapping pair, in file order of the later item.
/// The comparison is against the running maximum end, so A=[0,100],B=[10,20],C=[30,40] reports both
/// A/B and A/C. Cross-topic overlaps are not reported.
#[must_use]
pub fn same_topic_overlaps(annotations: &[Annotation]) -> Vec<OverlapError> {
    let mut by_slug: std::collections::BTreeMap<&str, Vec<&Annotation>> = std::collections::BTreeMap::new();
    for a in annotations {
        if a.topic.slug.is_empty() {
            continue;
        }
        by_slug.entry(a.topic.slug.as_str()).or_default().push(a);
    }
    let mut out = Vec::new();
    for (slug, mut group) in by_slug {
        group.sort_by(|a, b| a.start_ms().cmp(&b.start_ms()).then(a.end_ms().cmp(&b.end_ms())).then(a.id.cmp(&b.id)));
        let mut max_end = i64::MIN;
        let mut max_end_id: &str = "";
        let mut max_end_start = i64::MIN;
        for a in group {
            let start = a.start_ms();
            let end = a.end_ms();
            if end <= start {
                // Inverted/empty spans are reported by the validator, not as overlaps.
                continue;
            }
            if start < max_end {
                let overlap_start = start.max(max_end_start);
                let overlap_end = end.min(max_end);
                if overlap_start < overlap_end {
                    out.push(OverlapError { slug: slug.to_string(), a: max_end_id.to_string(), b: a.id.clone(), start_ms: overlap_start, end_ms: overlap_end });
                }
            }
            if end > max_end {
                max_end = end;
                max_end_id = a.id.as_str();
                max_end_start = start;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use afif_model::annotations::{Annotation, State, TopicValue};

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

    fn span(id: &str, slug: &str, start: i64, end: i64) -> Span {
        Span { id: id.to_string(), slug: slug.to_string(), start_ms: start, end_ms: end }
    }

    #[test]
    fn touching_spans_do_not_overlap() {
        let a = span("a", "language.profanity", 0, 100);
        let b = span("b", "language.profanity", 100, 200);
        let c = span("c", "language.profanity", 50, 150);
        assert!(!overlaps(&a, &b));
        assert!(overlaps(&a, &c));
        assert!(!overlaps(&a, &a));
    }

    #[test]
    fn lane_order_follows_the_taxonomy_not_the_data() {
        let items = [span("i", "sex.innuendo", 857_599, 866_032), span("k", "sex.kissing_romance", 891_682, 907_990), span("p", "language.profanity", 0, 100)];
        let lanes = lanes_for(&items);
        let slugs: Vec<&str> = lanes.iter().map(|l| l.slug.as_str()).collect();
        assert_eq!(slugs, ["sex.kissing_romance", "sex.innuendo", "language.profanity"]);
        let lanes2 = lanes_for(&[span("k2", "sex.kissing_romance", 5000, 6000), items[0].clone(), items[2].clone()]);
        let slugs2: Vec<&str> = lanes2.iter().map(|l| l.slug.as_str()).collect();
        assert_eq!(slugs, slugs2);
    }

    #[test]
    fn same_topic_overlap_grows_a_second_row() {
        let a = span("a", "language.profanity", 0, 100);
        let b = span("b", "language.profanity", 50, 150);
        let c = span("c", "sex.kissing_romance", 0, 100);
        let lanes = lanes_for(&[a, b, c]);
        let prof = lanes.iter().find(|l| l.slug == "language.profanity").unwrap();
        assert_eq!(prof.row_count, 2);
        assert_ne!(prof.row_of_id("a"), prof.row_of_id("b"));
        let kiss = lanes.iter().find(|l| l.slug == "sex.kissing_romance").unwrap();
        assert_eq!(kiss.row_count, 1);
    }

    #[test]
    fn pack_rows_respects_depth_and_touching() {
        let items = [span("a", "x.y", 0, 100), span("b", "x.y", 10, 20), span("c", "x.y", 30, 40), span("d", "x.y", 60, 160)];
        let (rows, count) = pack_rows(&items);
        assert_eq!(count, 2);
        let row = |id: &str| rows.iter().find(|(i, _)| i == id).map(|(_, r)| *r).unwrap();
        assert_eq!(row("b"), row("c"));
        assert_ne!(row("a"), row("b"));
        assert_eq!(row("d"), row("b"));

        let (rows2, count2) = pack_rows(&[span("a", "x.y", 0, 100), span("b", "x.y", 100, 200)]);
        assert_eq!(count2, 1);
        assert_eq!(rows2.iter().find(|(i, _)| i == "a").map(|(_, r)| *r), rows2.iter().find(|(i, _)| i == "b").map(|(_, r)| *r));
    }

    #[test]
    fn clusters_are_transitive_and_siblings_match() {
        let a = span("a", "x.y", 0, 100);
        let b = span("b", "x.z", 50, 150);
        let c = span("c", "x.w", 120, 200);
        let d = span("d", "x.v", 500, 600);
        let items = [a.clone(), b.clone(), c.clone(), d.clone()];
        let cs = clusters(&items);
        assert_eq!(cs.len(), 2);
        let mut first: Vec<&str> = cs[0].iter().map(|s| s.id.as_str()).collect();
        first.sort_unstable();
        assert_eq!(first, ["a", "b", "c"]);
        assert_eq!(cluster_of("b", &items).len(), 3);
        let sibs = siblings_of("b", &items);
        let mut sib_ids: Vec<&str> = sibs.iter().map(|s| s.id.as_str()).collect();
        sib_ids.sort_unstable();
        assert_eq!(sib_ids, ["a", "c"]);
    }

    #[test]
    fn same_topic_overlaps_report_every_pair_against_the_running_max() {
        let anns = vec![ann("a", "language.profanity", 0, 100), ann("b", "language.profanity", 10, 20), ann("c", "language.profanity", 30, 40)];
        let errs = same_topic_overlaps(&anns);
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].a, "a");
        assert_eq!(errs[0].b, "b");
        assert_eq!(errs[1].b, "c");
        // cross-topic overlap is fine
        let cross = vec![ann("a", "language.profanity", 0, 100), ann("b", "sex.kissing_romance", 10, 20)];
        assert!(same_topic_overlaps(&cross).is_empty());
        // touching is fine
        let touch = vec![ann("a", "language.profanity", 0, 100), ann("b", "language.profanity", 100, 200)];
        assert!(same_topic_overlaps(&touch).is_empty());
    }

    #[test]
    fn an_unknown_slug_goes_last_and_never_panics() {
        let lanes = lanes_for(&[span("x", "made.up.topic", 0, 100), span("k", "sex.kissing_romance", 0, 1)]);
        assert_eq!(lanes[0].slug, "sex.kissing_romance");
        assert_eq!(lanes[1].slug, "made.up.topic");
    }
}
