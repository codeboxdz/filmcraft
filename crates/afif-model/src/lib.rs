//! L1: serde types (Annotation, Hit, Event, Profile, Edit, Settings) and schema versions.
//!
//! These are the on-disk shapes shared with Warnwatch, so both apps can open the same library.
//! The field names are Warnwatch's serde names (snake_case, e.g. `span_ms`, `created_ms`), not the
//! camelCase of `docs/core-objects.md`, which is illustrative only. Rules for every type here:
//!
//! - Same field names, same field order, same defaults as Warnwatch, so a file written by one app
//!   is byte-compatible in shape with the other.
//! - A field this version does not know (a newer writer added it) is kept in `extra` and written
//!   back, never dropped.
//! - Status-like fields stay `String` on disk. The typed enums ([`annotations::State`],
//!   [`annotations::Modality`]) parse them leniently, so one odd value in a file never makes the
//!   whole file unreadable.
//! - Pure data only: no I/O, no clock, no policy. Reading, writing and validation live above.
//!
//! Not here yet: the machine layer (`Hit`, `Event`, ...). Those are read from the pipeline's
//! `derived/` files and are ported together with the manifest gate in `afif-library`.
//! The AI-edit tool request (`ToolRequest`, `SourceFingerprint`) belongs to `afif-edits`.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

use std::collections::BTreeMap;

use serde_json::Value;

pub mod annotations;
pub mod dismissed;
pub mod edits;
pub mod history;
pub mod profile;
pub mod settings;

pub use annotations::{ANNOTATIONS_FORMAT, Annotation, AnnotationsFile, LocaleText, Modality, State, TopicValue};
pub use dismissed::{DISMISSED_FORMAT, DismissedFile, DismissedHit};
pub use edits::{EDITS_FORMAT, Edit, EditsFile};
pub use history::{HistoryLine, HistoryOp};
pub use profile::{PROFILE_FORMAT, Profile, ProfileRule};
pub use settings::AppSettings;

/// Fields a newer writer added that this version does not know. Kept and written back verbatim.
pub type Extra = BTreeMap<String, Value>;

/// `skip_serializing_if` helper for `#[serde(flatten)] extra`.
pub(crate) fn extra_is_empty(extra: &Extra) -> bool {
    extra.is_empty()
}
