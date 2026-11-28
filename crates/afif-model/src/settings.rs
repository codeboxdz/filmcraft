//! `settings.json`: app settings shared with Warnwatch (not cut data).
//!
//! Warnwatch's three fields stay as they are. Afif's own preferences (shortcuts, window layout,
//! panel state) live in separate files owned by `afif-engine`, so this file never grows a field
//! Warnwatch does not know. Unknown fields are kept regardless.

use serde::{Deserialize, Serialize};

use crate::{Extra, extra_is_empty};

/// The text-size steps (Small / Normal / Large / Larger).
pub const FONT_SCALES: [f64; 4] = [0.9, 1.0, 1.15, 1.3];

/// The whole-window zoom ladder, like a browser's. Afif applies it as the UI zoom factor.
pub const ZOOM_STEPS: [f64; 12] = [0.5, 0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

/// The shared app settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Multiplier for every text size: one of [`FONT_SCALES`].
    pub font_scale: f64,
    /// The library root. `None` = the built-in default.
    pub library_root: Option<String>,
    /// The custom seed-engine command (Frame Editor): a shell template with `{image}`, `{prompt}`
    /// and `{out}` placeholders that must write the edited PNG to `{out}`.
    #[serde(default)]
    pub seed_command: Option<String>,
    /// The whole-window zoom, one of [`ZOOM_STEPS`]. `None` = never changed = 1.0.
    #[serde(default)]
    pub zoom: Option<f64>,
    /// Fields this version does not know, kept for the other app.
    #[serde(flatten, default, skip_serializing_if = "extra_is_empty")]
    pub extra: Extra,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings { font_scale: 1.0, library_root: None, seed_command: None, zoom: None, extra: Extra::new() }
    }
}

/// The index of the step in `steps` closest to `value` (the first one on a tie). A NaN or
/// infinite `value` still yields a valid index.
fn nearest_index(steps: &[f64], value: f64) -> usize {
    let mut best = 0;
    let mut best_dist = f64::INFINITY;
    for (i, step) in steps.iter().enumerate() {
        let dist = (step - value).abs();
        if dist < best_dist {
            best = i;
            best_dist = dist;
        }
    }
    best
}

/// Snap an arbitrary text scale to the nearest allowed step.
#[must_use]
pub fn nearest_font_scale(scale: f64) -> f64 {
    FONT_SCALES.get(nearest_index(&FONT_SCALES, scale)).copied().unwrap_or(1.0)
}

/// Snap an arbitrary zoom to the nearest ladder step.
#[must_use]
pub fn nearest_zoom(zoom: f64) -> f64 {
    ZOOM_STEPS.get(nearest_index(&ZOOM_STEPS, zoom)).copied().unwrap_or(1.0)
}

/// The zoom after `action` (`"in"`, `"out"`, `"reset"` or `"get"`), starting from `current`
/// snapped to the ladder first. `None` for an unknown action.
#[must_use]
pub fn zoom_next(current: f64, action: &str) -> Option<f64> {
    let i = nearest_index(&ZOOM_STEPS, current);
    let at = |idx: usize| ZOOM_STEPS.get(idx).copied().unwrap_or(1.0);
    match action {
        "in" => Some(at(i.saturating_add(1).min(ZOOM_STEPS.len().saturating_sub(1)))),
        "out" => Some(at(i.saturating_sub(1))),
        "reset" => Some(1.0),
        "get" => Some(at(i)),
        _ => None,
    }
}

impl AppSettings {
    /// The settings with every value snapped to what the app allows: the text size to a step, the
    /// zoom to the ladder. Run before writing, so the UI and the file never disagree.
    #[must_use]
    pub fn normalised(mut self) -> AppSettings {
        self.font_scale = nearest_font_scale(self.font_scale);
        self.zoom = self.zoom.map(nearest_zoom);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_normal_size_and_no_library_root() {
        let d = AppSettings::default();
        assert_eq!(d.font_scale, 1.0);
        assert!(d.library_root.is_none() && d.seed_command.is_none() && d.zoom.is_none());
    }

    #[test]
    fn the_ladders_are_ordered_and_contain_normal() {
        assert!(FONT_SCALES.windows(2).all(|w| w[0] < w[1]));
        assert!(FONT_SCALES.contains(&1.0));
        assert!(ZOOM_STEPS.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(nearest_zoom(1.0), 1.0);
    }

    #[test]
    fn unknown_scales_snap_to_the_nearest_step() {
        assert_eq!(nearest_font_scale(1.0), 1.0);
        assert_eq!(nearest_font_scale(0.95), 0.9);
        assert_eq!(nearest_font_scale(1.1), 1.15);
        assert_eq!(nearest_font_scale(9.0), 1.3);
    }

    #[test]
    fn hostile_numbers_still_snap_to_a_valid_step() {
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0] {
            assert!(FONT_SCALES.contains(&nearest_font_scale(v)), "{v}");
            assert!(ZOOM_STEPS.contains(&nearest_zoom(v)), "{v}");
        }
    }

    #[test]
    fn zoom_steps_walk_the_ladder_and_stop_at_the_ends() {
        assert_eq!(zoom_next(1.0, "in"), Some(1.1));
        assert_eq!(zoom_next(1.0, "out"), Some(0.9));
        assert_eq!(zoom_next(1.5, "reset"), Some(1.0));
        assert_eq!(zoom_next(3.0, "in"), Some(3.0));
        assert_eq!(zoom_next(0.5, "out"), Some(0.5));
        assert_eq!(zoom_next(1.0, "get"), Some(1.0));
        assert_eq!(zoom_next(1.0, "sideways"), None);
        assert_eq!(zoom_next(1.04, "in"), Some(1.1));
    }

    // Ported from Warnwatch: an old settings file has no `zoom` and no `seed_command`.
    #[test]
    fn old_settings_files_still_load() {
        let s: AppSettings = serde_json::from_str(r#"{"font_scale":1.0,"library_root":null}"#).unwrap();
        assert!(s.zoom.is_none() && s.seed_command.is_none());
    }

    #[test]
    fn settings_round_trip_and_keep_unknown_fields() {
        let s = AppSettings { font_scale: 1.15, library_root: Some("/tmp/lib".into()), seed_command: None, zoom: Some(1.25), extra: Extra::new() };
        let txt = serde_json::to_string(&s).unwrap();
        assert!(txt.contains("font_scale"), "{txt}");
        let back: AppSettings = serde_json::from_str(&txt).unwrap();
        assert_eq!(back, s);

        let with_future: AppSettings = serde_json::from_str(r#"{"font_scale":1.0,"library_root":null,"theme":"dark"}"#).unwrap();
        assert_eq!(serde_json::to_value(&with_future).unwrap()["theme"], "dark");
    }

    #[test]
    fn normalising_snaps_text_size_and_zoom() {
        let s = AppSettings { font_scale: 1.1, zoom: Some(1.08), ..AppSettings::default() }.normalised();
        assert_eq!(s.font_scale, 1.15);
        assert_eq!(s.zoom, Some(1.1));
        assert_eq!(AppSettings::default().normalised().zoom, None);
    }
}
