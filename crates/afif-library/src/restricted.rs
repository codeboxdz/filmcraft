//! Restricted-vocabulary check for the export validator.
//!
//! Warnwatch's main protection is the word list named by `hits.json`, verified against the
//! manifest's `wordlist_sha256`. Restricted group transcript lines are kept too. Nothing here
//! exposes the patterns, the matched text or even a digest: callers get only a boolean and whether
//! a trustworthy source could be loaded.

use std::path::Path;

use crate::gate;
use crate::util::MAX_FILE_BYTES;

type Digest = [u8; 32];

fn digest(text: &str) -> Digest {
    use sha2::{Digest as _, Sha256};
    let mut h = Sha256::new();
    h.update(text.to_lowercase().as_bytes());
    let out = h.finalize();
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(&out);
    bytes
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// An opaque checker. No accessor returns vocabulary; `matches` is the only question callers may
/// ask, and `verified` reports whether a trusted source was loaded at all.
pub struct RestrictedChecker {
    patterns: Vec<String>,
    line_digests: Vec<Digest>,
    verified: bool,
}

impl RestrictedChecker {
    /// An unverified checker for callers that have no cut context (tests, empty preflight).
    #[must_use]
    pub fn unverified() -> Self {
        Self { patterns: Vec::new(), line_digests: Vec::new(), verified: false }
    }

    #[must_use]
    pub fn verified(&self) -> bool {
        self.verified
    }

    /// Warnwatch's rule: lowercased text contains a restricted pattern anywhere. The restricted
    /// transcript lines are additionally checked as whole strings and as tokens.
    #[must_use]
    pub fn matches(&self, text: &str) -> bool {
        let low = text.to_lowercase();
        if self.patterns.iter().any(|p| low.contains(p)) {
            return true;
        }
        if self.line_digests.contains(&digest(low.trim())) {
            return true;
        }
        low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).any(|w| self.line_digests.contains(&digest(w)))
    }
}

/// Patterns from a hash-verified word list. Any failure returns an empty list; the caller reports
/// "unverified" separately when no source at all could be trusted.
fn wordlist_patterns(path: &Path, expected: &str) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
    if bytes.len() as u64 > MAX_FILE_BYTES || expected.is_empty() || sha256_hex(&bytes) != expected {
        return Vec::new();
    }
    let Ok(wordlist) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new() };
    let Some(entries) = wordlist.get("entries").and_then(|e| e.as_array()) else { return Vec::new() };
    entries
        .iter()
        .filter(|entry| entry.get("restricted").and_then(|r| r.as_bool()) == Some(true))
        .filter_map(|entry| entry.get("pattern").and_then(|p| p.as_str()))
        .filter(|p| !p.trim().is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Build the checker from the cut's manifest-verified `hits.json` and its word list. A missing or
/// mismatched source yields an unverified checker, never an empty "clean" one.
#[must_use]
pub fn restricted_checker(cut_dir: &Path) -> RestrictedChecker {
    let manifest_path = cut_dir.join("audio/derived/manifest.json");
    let Ok(manifest_bytes) = std::fs::read(&manifest_path) else {
        return RestrictedChecker { patterns: Vec::new(), line_digests: Vec::new(), verified: false };
    };
    let Ok(verified) = gate::verify(&manifest_path) else {
        return RestrictedChecker { patterns: Vec::new(), line_digests: Vec::new(), verified: false };
    };
    let Some(hits_bytes) = verified.bytes("hits.json") else {
        return RestrictedChecker { patterns: Vec::new(), line_digests: Vec::new(), verified: false };
    };
    if hits_bytes.len() as u64 > MAX_FILE_BYTES {
        return RestrictedChecker { patterns: Vec::new(), line_digests: Vec::new(), verified: false };
    }
    let Ok(hits) = serde_json::from_slice::<serde_json::Value>(hits_bytes) else {
        return RestrictedChecker { patterns: Vec::new(), line_digests: Vec::new(), verified: false };
    };

    let mut patterns = Vec::new();
    let mut line_digests = Vec::new();
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).unwrap_or_default();
    let expected = manifest.get("inputs").and_then(|i| i.get("wordlist_sha256")).and_then(|v| v.as_str()).unwrap_or("").to_string();
    if let Some(path) = hits.get("wordlist_file").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
        patterns = wordlist_patterns(Path::new(path), &expected);
    }
    if let Some(groups) = hits.get("groups").and_then(|g| g.as_array()) {
        for group in groups {
            if group.get("restricted").and_then(|r| r.as_bool()) != Some(true) {
                continue;
            }
            if let Some(text) = group.get("text").and_then(|t| t.as_object()) {
                for value in text.values().filter_map(|v| v.as_str()) {
                    let d = digest(value);
                    if !line_digests.contains(&d) {
                        line_digests.push(d);
                    }
                }
            }
        }
    }
    let verified = !patterns.is_empty() || !line_digests.is_empty();
    RestrictedChecker { patterns, line_digests, verified }
}
