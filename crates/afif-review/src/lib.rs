//! L2: annotation store, history with undo and redo, dismissed hits, templates, overlap rules, validator.
//!
//! This crate owns review mutations over on-disk Warnwatch-compatible files under `<cut>/review/**`.
//! It must not depend on UI crates and must never write outside review-owned files.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

pub mod disk;
pub mod dismissed;
pub mod error;
pub mod history;
pub mod overlap;
pub mod patch;
pub mod store;
pub mod template;
pub mod validate;

pub use error::{HistoryError, PatchError, Result, ReviewError};
pub use patch::{AnnotationPatch, WriteOutcome};
pub use store::{AnnotationStore, new_annotation_id};
