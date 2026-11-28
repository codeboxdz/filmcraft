//! Read-only annotation lanes in the Timeline panel.
//!
//! One lane per topic, in `afif-taxonomy`'s fixed order (`afif_review::overlap::lanes_for`). Lanes
//! are drawn in a band above the video tracks and use the Timeline's own `Layout`, so they share
//! its playhead, zoom and scroll. Only spans whose x range intersects the visible content are
//! drawn; with hundreds of annotations over a long cut the cost stays proportional to what is on
//! screen. Lane and span rectangles are registered as automation elements.

use afif_model::annotations::Annotation;
use afif_review::overlap::{Lane, Span, lanes_for};
use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::FilmcraftApp;
use crate::theme::Tokens;

use super::Layout;

const LANE_H: f32 = 18.0;
const MAX_BAND_H: f32 = 144.0;

/// The band's height for the current annotations, capped so the tracks keep most of the panel.
pub(crate) fn band_height(app: &FilmcraftApp) -> f32 {
    (lanes(app).len() as f32 * LANE_H).min(MAX_BAND_H)
}

/// All lanes in taxonomy order. By default only topics that have annotations are shown; the
/// "All topic lanes" toggle in the Review panel adds the empty ones too.
fn lanes(app: &FilmcraftApp) -> Vec<Lane> {
    let spans: Vec<Span> = app
        .ui
        .review_panel
        .annotations
        .iter()
        .filter_map(|a| serde_json::from_value::<Annotation>(a.clone()).ok())
        .map(|a| Span::from_annotation(&a))
        .collect();
    let mut lanes = lanes_for(&spans);
    if app.ui.review_panel.show_all_lanes {
        for topic in afif_taxonomy::topics() {
            if !lanes.iter().any(|l| l.slug == topic.slug) {
                lanes.push(Lane {
                    slug: topic.slug.to_string(),
                    category: topic.slug.split('.').next().unwrap_or(topic.slug).to_string(),
                    items: Vec::new(),
                    row_of: Vec::new(),
                    row_count: 1,
                });
            }
        }
    }
    lanes
}

/// Colour by **state**, from theme tokens only: draft is dim, work in progress is yellow, validated
/// is green, disputed is the danger token. Draft uses the hot-text blue so it stays visible on the
/// dark timeline background.
fn state_color(state: &str, t: Tokens) -> Color32 {
    match state {
        "validated" => t.render_green,
        "disputed" => t.danger,
        "needs_review" | "needs_changes" => t.render_yellow,
        _ => t.hot_text,
    }
}

fn lane_label(slug: &str) -> String {
    let label = slug.rsplit('.').next().unwrap_or(slug).replace('_', " ");
    let mut chars = label.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// A wheel over the band scrolls the lanes instead of zooming or scrolling the tracks.
pub(crate) fn wheel(app: &mut FilmcraftApp, pointer: egui::Pos2, delta_y: f32, band: Rect) -> bool {
    if delta_y == 0.0 || !band.contains(pointer) {
        return false;
    }
    let lanes = lanes(app);
    let total = lanes.len() as f32 * LANE_H;
    let max = (total - band.height()).max(0.0);
    let scroll = &mut app.ui.review_panel.lane_scroll;
    *scroll = (*scroll + delta_y).clamp(0.0, max);
    true
}

/// Paint the band and handle clicks on visible spans.
pub(crate) fn paint(app: &mut FilmcraftApp, painter: &egui::Painter, layout: &Layout, band: Rect, t: Tokens) {
    if band.height() <= 0.0 {
        return;
    }
    let lanes = lanes(app);
    let max_scroll = (lanes.len() as f32 * LANE_H - band.height()).max(0.0);
    app.ui.review_panel.lane_scroll = app.ui.review_panel.lane_scroll.clamp(0.0, max_scroll);
    let scroll = app.ui.review_panel.lane_scroll;
    let states: Vec<(String, String)> = app
        .ui
        .review_panel
        .annotations
        .iter()
        .filter_map(|a| {
            let id = a.get("id")?.as_str()?.to_string();
            let state = a.get("state")?.as_str()?.to_string();
            Some((id, state))
        })
        .collect();
    let selected = app.ui.review_panel.selected_annotation.clone();
    let header_right = layout.content.min.x;
    // The band (with labels) starts at the panel edge; spans are additionally clipped to the
    // content area so they never paint under the track headers.
    let clipped = painter.with_clip_rect(Rect::from_min_max(pos2(band.min.x, band.min.y), pos2(layout.content.max.x, band.max.y)));
    let spans_clipped = painter.with_clip_rect(band.intersect(layout.content));

    for (i, lane) in lanes.iter().enumerate() {
        let y = band.min.y + i as f32 * LANE_H - scroll;
        if y + LANE_H < band.min.y || y > band.max.y {
            continue;
        }
        let row = Rect::from_min_max(pos2(band.min.x, y), pos2(layout.content.max.x, y + LANE_H));
        clipped.rect_filled(row, 0.0, if i % 2 == 0 { t.tl_track_bg } else { t.tl_track_bg_alt });
        clipped.line_segment([pos2(row.min.x, y + LANE_H - 0.5), pos2(row.max.x, y + LANE_H - 0.5)], Stroke::new(1.0, t.separator));
        let label = lane_label(&lane.slug);
        clipped.text(pos2(band.min.x + 6.0, y + 3.0), Align2::LEFT_TOP, &label, Tokens::ui(10.0), t.text_dim);
        app.auto.add(
            &format!("timeline.review.lane.{lane_slug}", lane_slug = lane.slug),
            Rect::from_min_max(pos2(band.min.x, y), pos2(header_right, y + LANE_H)),
            &label,
        );

        for span in &lane.items {
            let Some(rect) = span_rect(layout, y, lane, span, 4.0) else { continue };
            let state = states.iter().find(|(id, _)| id == &span.id).map(|(_, s)| s.as_str()).unwrap_or("draft");
            let color = state_color(state, t);
            let is_selected = selected.as_deref() == Some(span.id.as_str());
            spans_clipped.rect_filled(rect, 3.0, color.gamma_multiply(if is_selected { 1.0 } else { 0.7 }));
            spans_clipped.rect_stroke(rect, 3.0, Stroke::new(if is_selected { 2.0 } else { 1.0 }, color), StrokeKind::Inside);
            if rect.width() > 34.0 {
                spans_clipped.text(rect.min + vec2(4.0, 1.0), Align2::LEFT_TOP, &label, Tokens::ui(10.0), t.text);
            }
        }
    }

    clipped.rect_stroke(band, 0.0, Stroke::new(1.0, t.separator), StrokeKind::Inside);
}

/// The on-screen rectangle of one visible span. A two-second span is a fraction of a pixel when
/// the whole cut is in view, so it gets a small floor to stay visible and clickable; the stored
/// time is unchanged.
fn span_rect(layout: &Layout, y: f32, lane: &Lane, span: &Span, min_width: f32) -> Option<Rect> {
    let x0 = (layout.content.min.x + ((span.start_ms as f64 / 1000.0 - layout.scroll) * layout.pps).max(0.0) as f32).max(layout.content.min.x);
    let x1 = (layout.content.min.x + ((span.end_ms as f64 / 1000.0 - layout.scroll) * layout.pps).max(0.0) as f32).min(layout.content.max.x);
    let x1 = (x1 + min_width.min(layout.content.max.x - x0)).min(layout.content.max.x);
    if x1 <= x0 {
        return None;
    }
    let sub = lane.row_of_id(&span.id).unwrap_or(0);
    let top = y + 2.0 + (sub % 2) as f32 * (LANE_H / 2.0);
    let rect = Rect::from_min_max(pos2(x0, top), pos2(x1, (y + LANE_H - 2.0).min(top + LANE_H / 2.0)));
    (rect.height() > 0.0).then_some(rect)
}

/// Span interactions are registered **after** the Timeline's own full-area interaction, so the
/// span wins the tie when both widgets cover the same point.
pub(crate) fn interact(app: &mut FilmcraftApp, ui: &mut egui::Ui, layout: &Layout, band: Rect) {
    if band.height() <= 0.0 {
        return;
    }
    let lanes = lanes(app);
    let scroll = app.ui.review_panel.lane_scroll;
    for (i, lane) in lanes.iter().enumerate() {
        let y = band.min.y + i as f32 * LANE_H - scroll;
        if y + LANE_H < band.min.y || y > band.max.y {
            continue;
        }
        let label = lane_label(&lane.slug);
        for span in &lane.items {
            // The hit rect is the true span: painted minimum widths must not make two adjacent
            // spans steal each other's clicks.
            let Some(rect) = span_rect(layout, y, lane, span, 0.0) else { continue };
            let id = format!("timeline.review.span.{id}", id = span.id);
            let response = ui.interact(rect, egui::Id::unique(&id), Sense::click());
            app.auto.add_response(&id, &response, &label);
            if response.clicked() {
                app.ui.review_panel.selected_annotation = Some(span.id.clone());
                crate::panels::review::seek_ms(app, span.start_ms);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_annotations_make_lanes_in_taxonomy_order() {
        let text = include_str!("../../../../../fixtures/review-fr-s01e04/review/annotations.json");
        let file: afif_model::annotations::AnnotationsFile = serde_json::from_str(text).unwrap();
        let spans: Vec<Span> = file.annotations.iter().map(Span::from_annotation).collect();
        let lanes = lanes_for(&spans);
        let order = |slug: &str| afif_taxonomy::topics().iter().position(|t| t.slug == slug).unwrap();
        for pair in lanes.windows(2) {
            assert!(order(&pair[0].slug) < order(&pair[1].slug), "{} before {}", pair[0].slug, pair[1].slug);
        }
        assert!(lanes.iter().all(|l| !l.items.is_empty()));
    }
}
