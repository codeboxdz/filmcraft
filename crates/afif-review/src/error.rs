//! Errors from the annotation store, history, overlap rules and validator.
//!
//! Every variant reads as a sentence a person or an agent can act on. No `unwrap`/`expect`/panic
//! in non-test code: callers get these through [`crate::Result`].

use std::fmt;
use std::path::PathBuf;

/// The result type for `afif-review`.
pub type Result<T> = std::result::Result<T, ReviewError>;

/// What can go wrong when reading, changing, validating or replaying review data.
#[derive(Debug)]
pub enum ReviewError {
    /// A file could not be read.
    Read { path: PathBuf, source: std::io::Error },
    /// A file could not be written.
    Write { path: PathBuf, source: std::io::Error },
    /// A JSON file could not be parsed.
    Json { path: PathBuf, source: serde_json::Error },
    /// The on-disk format is not the one this version reads.
    UnsupportedFormat { path: PathBuf, found: String, expected: &'static str },
    /// A patch or a stored value breaks a review rule.
    Patch(PatchError),
    /// A history reference names a file or a line that cannot be read.
    History(HistoryError),
}

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReviewError::Read { path, source } => write!(f, "could not read {}: {source}", path.display()),
            ReviewError::Write { path, source } => write!(f, "could not write {}: {source}", path.display()),
            ReviewError::Json { path, source } => write!(f, "{} is not valid JSON: {source}", path.display()),
            ReviewError::UnsupportedFormat { path, found, expected } => {
                write!(f, "{} has format {found:?}, but this version reads {expected:?}", path.display())
            }
            ReviewError::Patch(e) => write!(f, "{e}"),
            ReviewError::History(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReviewError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReviewError::Read { source, .. } | ReviewError::Write { source, .. } => Some(source),
            ReviewError::Json { source, .. } => Some(source),
            ReviewError::UnsupportedFormat { .. } => None,
            ReviewError::Patch(e) => Some(e),
            ReviewError::History(e) => Some(e),
        }
    }
}

impl From<PatchError> for ReviewError {
    fn from(value: PatchError) -> Self {
        Self::Patch(value)
    }
}

impl From<HistoryError> for ReviewError {
    fn from(value: HistoryError) -> Self {
        Self::History(value)
    }
}

/// A rule a patch or an annotation value breaks. These messages match Warnwatch's wording where a
/// Warnwatch client may already show them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    /// The annotation id was not found.
    NotFound(String),
    /// `state` is not one of the five workflow states.
    BadState(String),
    /// `modality` is not audio/visual/both (or the override flag carried no value).
    BadModality(String),
    /// The description's locale key is not `en` or `fr`.
    BadLocale(String),
    /// A description is longer than 140 characters.
    DescriptionTooLong { locale: String, len: usize },
    /// The span is not a positive `[start, end]` range.
    BadSpan { start: i64, end: i64 },
    /// The topic slug is not in the taxonomy.
    UnknownTopic(String),
    /// The tier is outside 1-4.
    BadTier(u8),
    /// A tag is not allowed for the topic.
    BadTag { tag: String, slug: String },
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PatchError::NotFound(id) => write!(f, "annotation {id} not found"),
            PatchError::BadState(s) => write!(f, "invalid state {s:?}"),
            PatchError::BadModality(m) => write!(f, "invalid modality {m:?} (audio, visual or both)"),
            PatchError::BadLocale(loc) => write!(f, "invalid locale {loc:?} (en or fr)"),
            PatchError::DescriptionTooLong { locale, len } => {
                write!(f, "description.{locale} is {len} characters (max 140)")
            }
            PatchError::BadSpan { start, end } => write!(f, "span [{start}, {end}] is not a positive ms range"),
            PatchError::UnknownTopic(slug) => write!(f, "unknown topic {slug:?}"),
            PatchError::BadTier(tier) => write!(f, "tier {tier} is outside 1-4"),
            PatchError::BadTag { tag, slug } => write!(f, "tag {tag:?} is not allowed for {slug:?}"),
        }
    }
}

impl std::error::Error for PatchError {}

/// A history reference that cannot be resolved or applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryError {
    /// The reference string is not `<file>:<line>`.
    BadRef(String),
    /// The referenced ops file does not exist.
    MissingFile(String),
    /// The referenced line number is past the end of the file.
    MissingLine { file: String, line: usize },
    /// The referenced line is not a change that can be undone/redone.
    NotAChange { file: String, line: usize },
    /// An undo/redo could not be applied because the file state does not match.
    Conflict(String),
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HistoryError::BadRef(r) => write!(f, "history reference {r:?} is not <ops-file>:<line>"),
            HistoryError::MissingFile(name) => write!(f, "history file {name:?} was not found"),
            HistoryError::MissingLine { file, line } => write!(f, "history file {file:?} has no line {line}"),
            HistoryError::NotAChange { file, line } => write!(f, "{file}:{line} is not an undoable change"),
            HistoryError::Conflict(msg) => write!(f, "history conflict: {msg}"),
        }
    }
}

impl std::error::Error for HistoryError {}
