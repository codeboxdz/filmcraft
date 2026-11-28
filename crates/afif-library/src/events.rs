//! `language_events.json`: the spec-shaped burst summary. An event is a burst of hits of one category
//! (up to 45 s wide), not one occurrence, so a player must never mute from it; the occurrence layer is
//! [`crate::hits`]. There is no text in an event: the description is a template sentence.
//!
//! `confidence` is always null in the pipeline's output and is not read ("do not show a number that
//! does not exist").

use afif_time::Ms;
use serde::Serialize;
use serde_json::Value;

use crate::util::{count_of, ms_of, str_list, str_of, tier_of};

/// More events than this in one file are counted as skipped.
const MAX_EVENTS: usize = 200_000;

/// One burst.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub id: Option<String>,
    /// `language.profanity`, `language.blasphemy`, …
    pub topic: Option<String>,
    /// Highest tier in the burst, 1 to 4.
    pub severity: Option<u8>,
    pub start_ms: Option<Ms>,
    pub end_ms: Option<Ms>,
    pub modality: Option<String>,
    pub tags: Vec<String>,
    /// Number of hits fused into the burst.
    pub count: Option<u32>,
    /// A template sentence (`Profanity (tier 2), 3 occurrences.`).
    pub description: Option<String>,
    pub source: Option<String>,
    pub model: Option<String>,
    pub status: Option<String>,
    /// The hit groups the burst was built from.
    pub hit_ids: Vec<String>,
    pub taxonomy_version: Option<String>,
    pub rubric_version: Option<String>,
}

/// A parsed events file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventsLayer {
    pub events: Vec<Event>,
    /// Items that were not objects, or beyond the cap.
    pub skipped: usize,
}

fn event_from(v: &Value) -> Option<Event> {
    let o = v.as_object()?;
    Some(Event {
        id: str_of(o, "id"),
        topic: str_of(o, "topic"),
        severity: tier_of(o, "severity"),
        start_ms: o.get("start_ms").and_then(ms_of),
        end_ms: o.get("end_ms").and_then(ms_of),
        modality: str_of(o, "modality"),
        tags: str_list(o, "tags"),
        count: count_of(o, "count"),
        description: str_of(o, "description"),
        source: str_of(o, "source"),
        model: str_of(o, "model"),
        status: str_of(o, "status"),
        hit_ids: str_list(o, "hit_ids"),
        taxonomy_version: str_of(o, "taxonomy_version"),
        rubric_version: str_of(o, "rubric_version"),
    })
}

/// Parses `language_events.json` bytes (already verified by the gate).
///
/// # Errors
/// A sentence when the bytes are not a JSON array.
pub(crate) fn parse_events(bytes: &[u8]) -> Result<EventsLayer, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("events unreadable ({e})"))?;
    let items = v.as_array().ok_or_else(|| "events file is not a JSON array".to_string())?;
    let events: Vec<Event> = items.iter().take(MAX_EVENTS).filter_map(event_from).collect();
    Ok(EventsLayer { skipped: items.len().saturating_sub(events.len()), events })
}

#[cfg(test)]
mod tests {
    use super::parse_events;
    use crate::testutil::fixture;

    #[test]
    fn the_real_events_parse() {
        for name in ["en-events.json", "fr-events.json"] {
            let raw = fixture(name);
            let layer = parse_events(raw.as_bytes()).expect("parses");
            assert_eq!(layer.skipped, 0, "{name}");
            assert_eq!(layer.events.len(), raw.matches("\"topic\":").count(), "{name}");
            for e in &layer.events {
                assert!(e.topic.as_deref().is_some_and(|t| t.starts_with("language.")), "{name}: {:?}", e.topic);
                assert!(e.severity.is_some(), "{name}");
                assert!(matches!((e.start_ms, e.end_ms), (Some(s), Some(t)) if t >= s), "{name}: {:?}", (e.start_ms, e.end_ms));
            }
        }
    }

    #[test]
    fn hostile_events_are_contained() {
        let raw = br#"[1,"x",{"id":"evt_a","severity":0,"start_ms":-1,"end_ms":"9","hit_ids":["hit_1",5]}]"#;
        let layer = parse_events(raw).expect("parses");
        assert_eq!(layer.skipped, 2);
        let e = layer.events.first().expect("event");
        assert_eq!((e.severity, e.start_ms, e.end_ms), (None, None, None));
        assert_eq!(e.hit_ids, ["hit_1"]);
        assert!(parse_events(b"{}").is_err());
    }
}
