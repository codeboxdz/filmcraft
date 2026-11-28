//! The manifest gate: a port of the pipeline's `manifest.verify()` that also hands back the bytes it hashed.
//!
//! Contract (pipeline `manifest.py`, step 09): a derived set is complete and consistent when its
//! manifest exists, is a `pipeline.manifest/1` file, and every file it lists is present with the
//! listed sha256. Never read derived files without passing this first.
//!
//! The bytes that were hashed are the bytes returned in [`Verified`], so a file cannot change
//! between the check and the parse. Stricter than Python in one way: a listed name that is not a
//! plain file name (empty, `.`, `..`, a path separator) is a problem, so a hostile manifest cannot
//! make the reader open files outside the manifest's directory.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::util::{MAX_FILE_BYTES, clip, file_label, read_bounded};

/// The only manifest format this reader accepts.
pub const MANIFEST_FORMAT: &str = "pipeline.manifest/1";

/// A manifest listing more files than this is refused (the pipeline writes about six).
const MAX_LISTED_FILES: usize = 64;

/// Lower-case hex sha256, the form the manifest stores.
pub(crate) fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Why a derived set may not be read. Each case reads as a sentence the UI can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateError {
    /// The manifest file does not exist: a build is running, crashed, or never ran.
    Missing(String),
    /// The manifest exists but cannot be read or parsed.
    Unreadable(String),
    /// The manifest parsed but is not a `pipeline.manifest/1` file.
    NotAManifest(String),
    /// Listed files that are missing, changed or unreadable (one sentence each).
    Problems(Vec<String>),
}

impl GateError {
    /// The problems as separate lines, for a list in the UI.
    #[must_use]
    pub fn problems(&self) -> Vec<String> {
        match self {
            Self::Problems(p) => p.clone(),
            other => vec![other.to_string()],
        }
    }
}

impl fmt::Display for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} is missing (build incomplete or never run)"),
            Self::Unreadable(why) => write!(f, "{why}"),
            Self::NotAManifest(name) => write!(f, "{name} is not a {MANIFEST_FORMAT} file"),
            Self::Problems(p) => write!(f, "{}", p.join("; ")),
        }
    }
}

impl std::error::Error for GateError {}

/// A derived set that passed the gate, with the verified contents of every listed file.
#[derive(Debug, Clone)]
pub struct Verified {
    dir: PathBuf,
    stage: Option<String>,
    lang: Option<String>,
    inputs: Value,
    files: BTreeMap<String, Vec<u8>>,
}

impl Verified {
    /// The verified bytes of a file the manifest lists; `None` when it is not listed.
    #[must_use]
    pub fn bytes(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(Vec::as_slice)
    }

    /// Whether the manifest lists `name`.
    #[must_use]
    pub fn lists(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// The directory the manifest sits in.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The stage that wrote the set (`audio.rebuild`), when the manifest says.
    #[must_use]
    pub fn stage(&self) -> Option<&str> {
        self.stage.as_deref()
    }

    /// The language the manifest records.
    #[must_use]
    pub fn lang(&self) -> Option<&str> {
        self.lang.as_deref()
    }

    /// What the result depends on (word list stamp, subtitle meta, versions).
    #[must_use]
    pub fn inputs(&self) -> &Value {
        &self.inputs
    }
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// Verifies the manifest at `manifest` (a path to the manifest file itself). The files it lists are
/// relative to the manifest's own directory.
///
/// # Errors
/// A [`GateError`] naming why the set must not be read.
pub fn verify(manifest: &Path) -> Result<Verified, GateError> {
    let label = file_label(manifest);
    if !manifest.is_file() {
        return Err(GateError::Missing(label));
    }
    let raw = read_bounded(manifest, MAX_FILE_BYTES).map_err(GateError::Unreadable)?;
    let man: Value = serde_json::from_slice(&raw).map_err(|e| GateError::Unreadable(format!("{label} unreadable ({e})")))?;
    let listed = match (man.get("format").and_then(Value::as_str), man.get("files").and_then(Value::as_object)) {
        (Some(MANIFEST_FORMAT), Some(files)) => files,
        _ => return Err(GateError::NotAManifest(label)),
    };
    if listed.len() > MAX_LISTED_FILES {
        return Err(GateError::Problems(vec![format!("{label} lists {} files (more than {MAX_LISTED_FILES})", listed.len())]));
    }
    let dir = manifest.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let mut files = BTreeMap::new();
    let mut problems = Vec::new();
    for (name, want) in listed {
        if !is_plain_name(name) {
            problems.push(format!("{}: not a plain file name", clip(name).chars().take(80).collect::<String>()));
            continue;
        }
        let path = dir.join(name);
        if !path.is_file() {
            problems.push(format!("{name}: missing"));
            continue;
        }
        match read_bounded(&path, MAX_FILE_BYTES) {
            Err(e) => problems.push(e),
            Ok(bytes) if want.get("sha256").and_then(Value::as_str) == Some(sha256_hex(&bytes).as_str()) => {
                files.insert(name.clone(), bytes);
            }
            Ok(_) => problems.push(format!("{name}: content differs from the manifest")),
        }
    }
    if !problems.is_empty() {
        return Err(GateError::Problems(problems));
    }
    Ok(Verified {
        dir,
        stage: man.get("stage").and_then(Value::as_str).map(clip),
        lang: man.get("lang").and_then(Value::as_str).map(clip),
        inputs: man.get("inputs").cloned().unwrap_or(Value::Null),
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::{GateError, sha256_hex, verify};
    use crate::testutil::{TempDir, fixture, write, write_with_manifest};

    #[test]
    fn a_complete_set_passes_and_returns_the_hashed_bytes() {
        let hits = fixture("en-hits.json");
        let dir = TempDir::new("gate-ok");
        write_with_manifest(&dir.path, "manifest.json", &[("hits.json", &hits)]);
        let v = verify(&dir.path.join("manifest.json")).expect("verifies");
        assert_eq!(v.bytes("hits.json"), Some(hits.as_bytes()));
        assert_eq!(v.lang(), Some("en"));
        assert!(!v.lists("quality.json"));
    }

    #[test]
    fn a_changed_file_fails_the_gate() {
        let dir = TempDir::new("gate-changed");
        write_with_manifest(&dir.path, "manifest.json", &[("hits.json", &fixture("fr-hits.json"))]);
        write(&dir.path, "hits.json", "{\"groups\":[]}");
        let err = verify(&dir.path.join("manifest.json")).expect_err("must fail");
        assert_eq!(err, GateError::Problems(vec!["hits.json: content differs from the manifest".into()]));
    }

    #[test]
    fn a_missing_manifest_or_file_is_reported_not_raised() {
        let dir = TempDir::new("gate-missing");
        let err = verify(&dir.path.join("manifest.json")).expect_err("no manifest");
        assert!(err.to_string().contains("manifest.json is missing"), "{err}");

        write_with_manifest(&dir.path, "manifest.json", &[("hits.json", "{}")]);
        std::fs::remove_file(dir.path.join("hits.json")).expect("remove");
        let err = verify(&dir.path.join("manifest.json")).expect_err("no file");
        assert_eq!(err.problems(), vec!["hits.json: missing".to_string()]);
    }

    #[test]
    fn a_file_that_is_not_a_manifest_is_refused() {
        let dir = TempDir::new("gate-format");
        for body in ["not json", "{}", "[]", "{\"format\":\"other/1\",\"files\":{}}", "{\"format\":\"pipeline.manifest/1\"}"] {
            write(&dir.path, "manifest.json", body);
            assert!(verify(&dir.path.join("manifest.json")).is_err(), "{body}");
        }
    }

    #[test]
    fn a_hostile_manifest_cannot_reach_outside_its_directory() {
        let dir = TempDir::new("gate-escape");
        write(&dir.path, "secret.txt", "outside");
        let inner = dir.path.join("derived");
        let hash = sha256_hex(b"outside");
        let body = format!("{{\"format\":\"pipeline.manifest/1\",\"files\":{{\"../secret.txt\":{{\"sha256\":\"{hash}\"}},\"\":{{}},\"a/b\":{{}}}}}}");
        write(&inner, "manifest.json", &body);
        let err = verify(&inner.join("manifest.json")).expect_err("must fail");
        assert_eq!(err.problems().len(), 3, "{err}");
        assert!(err.problems().iter().all(|p| p.contains("not a plain file name")), "{err}");
    }

    #[test]
    fn an_empty_listing_passes_with_nothing_to_read() {
        let dir = TempDir::new("gate-empty");
        write(&dir.path, "manifest.json", "{\"format\":\"pipeline.manifest/1\",\"files\":{}}");
        let v = verify(&dir.path.join("manifest.json")).expect("verifies");
        assert!(v.bytes("hits.json").is_none());
    }
}
