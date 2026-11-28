//! `profile.json`: the player's filter grammar (`warnwatch.profile/1`), CCS §12.
//!
//! A profile says, per topic (or `"category."` prefix), whether to warn and what to do. This
//! module is the data only; the built-in default profile, rule matching and `action_for` live in
//! `afif-profile`. The profile is a user preference (app config dir), not cut data.

use serde::{Deserialize, Serialize};

use crate::{Extra, extra_is_empty};

/// The `format` value of a profile file.
pub const PROFILE_FORMAT: &str = "warnwatch.profile/1";

/// The rule kinds (`rule` on disk).
pub const RULES: [&str; 3] = ["ignore", "warn", "always"];

/// The action kinds (`action` on disk). `blur` has no bounding box yet and renders as a cut;
/// `patch` uses an accepted AI edit and falls back to `skip` without one.
pub const ACTIONS: [&str; 5] = ["skip", "mute", "blur", "none", "patch"];

fn default_min_severity() -> u8 {
    1
}

/// One profile rule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileRule {
    /// A spec slug (`"language.profanity"`) or a category prefix (`"language."`).
    pub topic: String,
    /// `"ignore"`, `"warn"` (only from `min_severity`) or `"always"`.
    pub rule: String,
    /// Lowest severity the rule applies to (1-4).
    #[serde(default = "default_min_severity")]
    pub min_severity: u8,
    /// `"skip"`, `"mute"`, `"blur"`, `"none"` or `"patch"`.
    pub action: String,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

impl ProfileRule {
    /// A rule with no unknown fields.
    #[must_use]
    pub fn new(topic: &str, rule: &str, min_severity: u8, action: &str) -> ProfileRule {
        ProfileRule { topic: topic.to_string(), rule: rule.to_string(), min_severity, action: action.to_string(), extra: Extra::new() }
    }
}

/// The whole profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub format: String,
    pub name: String,
    pub rules: Vec<ProfileRule>,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

impl Profile {
    /// A profile with the current format.
    #[must_use]
    pub fn new(name: &str, rules: Vec<ProfileRule>) -> Profile {
        Profile { format: PROFILE_FORMAT.to_string(), name: name.to_string(), rules, extra: Extra::new() }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_warnwatch_profile_round_trips_unchanged() {
        let json = r#"{"format":"warnwatch.profile/1","name":"custom","rules":[
            {"topic":"language.slurs_hate","rule":"always","min_severity":4,"action":"skip"},
            {"topic":"language.profanity","rule":"warn","min_severity":2,"action":"mute"}]}"#;
        let p: Profile = serde_json::from_str(json).unwrap();
        assert_eq!(p.rules.len(), 2);
        let again = serde_json::to_value(&p).unwrap();
        let original: Value = serde_json::from_str(json).unwrap();
        assert_eq!(again, original);
    }

    #[test]
    fn min_severity_defaults_to_one() {
        let json = r#"{"topic":"sex.","rule":"ignore","action":"none"}"#;
        let r: ProfileRule = serde_json::from_str(json).unwrap();
        assert_eq!(r.min_severity, 1);
    }

    #[test]
    fn unknown_rule_fields_survive() {
        let json = r#"{"topic":"sex.","rule":"warn","action":"skip","note":"kids"}"#;
        let r: ProfileRule = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_value(&r).unwrap()["note"], "kids");
    }

    #[test]
    fn constructors_use_the_current_format() {
        let p = Profile::new("t", vec![ProfileRule::new("sex.nudity", "always", 4, "skip")]);
        assert_eq!(p.format, PROFILE_FORMAT);
        assert!(RULES.contains(&"always") && ACTIONS.contains(&"patch"));
    }
}
