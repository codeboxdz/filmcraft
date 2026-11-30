//! L2: cut scanning, derived-file readers behind the manifest gate, restricted-text masking.
//!
//! Read-only. This crate never writes anything. It reads a cut's pipeline output
//! (`<cut>/audio/**`, `<cut>/status.json`) and the app's own preview files (`<cut>/review/preview/**`).
//!
//! Three rules shape the API:
//!
//! - **The manifest gate** ([`gate`]). A cut's `audio/derived/` files are read only when
//!   `derived/manifest.json` exists and every file it lists still matches its hash (the pipeline's
//!   `manifest.verify() == []`). The bytes that were hashed are the bytes that get parsed, so a file
//!   cannot change between the check and the read. A cut that fails the gate is still listed, with
//!   the problems, and shows no machine data.
//! - **Masking by construction** ([`hits`]). The types that leave this crate ([`HitGroup`],
//!   [`Event`]) have no field that can hold a matched word or a cue's text. The raw types that do are
//!   private to the module that parses them. Text of a restricted group is replaced by [`MASK`].
//! - **Hostile input**. Every file is size-bounded, every number from a file is range-checked,
//!   an item that does not parse is skipped and counted instead of failing the whole file, and the
//!   directory walk is bounded in depth and in entries visited.

pub mod cut;
pub mod events;
pub mod gate;
pub mod hits;
pub mod restricted;
pub mod scan;
pub mod status;

mod util;

pub use cut::{CutDetail, Peaks, PreviewFiles, QualityInfo, load_cut_detail};
pub use events::{Event, EventsLayer};
pub use gate::{GateError, Verified};
pub use hits::{HitGroup, HitsLayer, LocatedSpan, MASK};
pub use restricted::{RestrictedChecker, restricted_checker};
pub use scan::{CutSummary, DerivedState, LibraryScan, PendingCut, scan_library};
pub use status::{StageRecord, read_status};
pub use util::CutPath;

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::gate::sha256_hex;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// A scratch directory under the system temp dir, removed on drop.
    pub(crate) struct TempDir {
        pub(crate) path: PathBuf,
    }

    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("afif-library-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// Writes `content` to `root/rel`, creating the parent directories.
    pub(crate) fn write(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, content).unwrap();
    }

    /// Writes `files` into `dir` plus a manifest named `manifest` that lists them with their real hashes.
    pub(crate) fn write_with_manifest(dir: &Path, manifest: &str, files: &[(&str, &str)]) {
        std::fs::create_dir_all(dir).unwrap();
        let mut entries = Vec::new();
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
            entries.push(format!("\"{name}\":{{\"sha256\":\"{}\",\"bytes\":{}}}", sha256_hex(content.as_bytes()), content.len()));
        }
        let body = format!("{{\"format\":\"pipeline.manifest/1\",\"stage\":\"test\",\"lang\":\"en\",\"files\":{{{}}},\"inputs\":{{}}}}", entries.join(","));
        std::fs::write(dir.join(manifest), body).unwrap();
    }

    /// The real trimmed Warnwatch fixtures that were copied into `fixtures/` (see `fixtures/README.md`).
    pub(crate) fn fixture(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
    }
}
