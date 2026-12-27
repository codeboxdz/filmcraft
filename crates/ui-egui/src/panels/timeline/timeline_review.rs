//! Read-only annotation lanes in the Timeline panel.
//!
//! One lane per topic, in `afif-taxonomy`'s fixed order (`afif_review::overlap::lanes_for`). Lanes
//! are drawn in a band above the video tracks and use the Timeline's own `Layout`, so they share
//! its playhead, zoom and scroll. Only spans whose x range intersects the visible content are
//! drawn; with hundreds of annotations over a long cut the cost stays proportional to what is on
//! screen. Lane and span rectangles are registered as automation elements.

use std::collections::HashSet;

use afif_model::annotations::Annotation;
use afif_review::overlap::{Lane, Span, lanes_for};
use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::Value;

use crate::FilmcraftApp;
use crate::panels::review::HitSpan;
use crate::theme::Tokens;

use super::Layout;

const LANE_H: f32 = 18.0;
const HIT_LANE_H: f32 = 18.0;
const WAVE_H: f32 = 24.0;
/// Height of the Shots lane strip. The lane is commented out (see `paint`/`interact` below);
/// the constant stays so re-enabling is restoring the call sites and the height terms.
#[allow(dead_code)]
const SHOT_H: f32 = 14.0;
const MAX_BAND_H: f32 = 144.0;
/// Hit width of an annotation handle. Both handles stay inside their own span, so they cannot
/// steal a neighbouring span's click.
const HANDLE_HIT_W: f32 = 8.0;

/// Every topic, not just the 34 in the spec's v1 launch scope. The other nine are human-only, not
/// a bug or a filter in the lane renderer (W9).
fn all_topic_slugs() -> impl Iterator<Item = &'static str> {
    afif_taxonomy::topics().iter().map(|t| t.slug)
}

/// The band's height for the current annotations, capped so the tracks keep most of the panel.
pub(crate) fn band_height(app: &FilmcraftApp) -> f32 {
    // No SHOT_H term: the Shots lane is commented out, so no strip is reserved for it.
    HIT_LANE_H + (lanes(app).len() as f32 * LANE_H).min(MAX_BAND_H) + WAVE_H
}

/// The four bands of the review area, top to bottom: hits, annotation lanes, waveform, shots. One
/// place decides the geometry so painting, interaction and wheel scrolling cannot disagree.
/// The shots band is zero-height while the lane is commented out (see `paint`).
fn split(whole: Rect) -> (Rect, Rect, Rect, Rect) {
    let hits_bottom = (whole.min.y + HIT_LANE_H).min(whole.max.y);
    let hits = Rect::from_min_max(whole.min, pos2(whole.max.x, hits_bottom));
    let shots_top = whole.max.y;
    let wave_top = (shots_top - WAVE_H).max(hits_bottom);
    let lanes = Rect::from_min_max(pos2(whole.min.x, hits_bottom), pos2(whole.max.x, wave_top));
    let wave = Rect::from_min_max(pos2(whole.min.x, wave_top), pos2(whole.max.x, shots_top));
    let shots = Rect::from_min_max(pos2(whole.min.x, shots_top), whole.max);
    (hits, lanes, wave, shots)
}

/// Which end of an annotation span a drag is moving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Start,
    End,
}

impl Edge {
    fn as_str(self) -> &'static str {
        match self {
            Edge::Start => "start",
            Edge::End => "end",
        }
    }
}

/// The "open in Player" button for a span: just past its end, in the lane row. Span bars are
/// only half a lane tall, so the button sits beside the span at a legible size instead of
/// inside it. Only for spans wide enough to read as annotations at this zoom.
fn player_button_rect(rect: Rect) -> Option<Rect> {
    let s = 14.0;
    (rect.width() >= 24.0).then(|| Rect::from_min_size(pos2(rect.max.x + 2.0, rect.center().y - s / 2.0), vec2(s, s)))
}

/// The two handle hit rects of a span. They never overlap and never leave the span's own rect.
fn handle_rects(rect: Rect) -> (Rect, Rect) {
    let w = HANDLE_HIT_W.min(rect.width() / 2.0);
    (Rect::from_min_max(rect.min, pos2(rect.min.x + w, rect.max.y)), Rect::from_min_max(pos2(rect.max.x - w, rect.min.y), rect.max))
}

/// Hover copy for one machine hit in the hit lane. A machine hit is read-only until it becomes an
/// annotation, so the affordance is to select it and press Make annotation; a hit that already has
/// an annotation is the owner's to retime.
fn hit_hover_text(hit: &HitSpan) -> String {
    if hit.annotated { tl!("Already annotated").to_string() } else { tl!("Machine hit. Select it and press Make annotation to edit its span.").to_string() }
}

/// A retime drag in progress. `preview` is only drawn; `original` is restored on Escape.
#[derive(Clone, Debug)]
pub(crate) struct ReviewDrag {
    pub(crate) id: String,
    pub(crate) edge: Edge,
    pub(crate) original: [i64; 2],
    pub(crate) preview: [i64; 2],
    pub(crate) grab_ms: i64,
    pub(crate) cancelled: bool,
}

/// Snap a millisecond edge to the frame grid, then to the playhead or a neighbouring annotation
/// edge when one is within a few pixels. Shift disables the non-grid candidates. All annotation
/// lanes are searched, not just the one being edited: a scene can be cut against any topic.
/// Closest shot start within `tolerance_ms`, using binary search so a long shot list costs
/// O(log n) per dragged edge. Ties inside the shot list prefer the earlier start.
fn nearest_shot(shots: &[i64], ms: i64, tolerance_ms: i64) -> Option<i64> {
    if shots.is_empty() {
        return None;
    }
    let hi = shots.partition_point(|s| *s < ms);
    let lo = hi.checked_sub(1);
    let mut best: Option<(i64, i64)> = None;
    for i in [lo, Some(hi)].into_iter().flatten() {
        let shot = *shots.get(i)?;
        let d = (ms - shot).abs();
        if d <= tolerance_ms && best.is_none_or(|(bd, _)| d <= bd) {
            best = Some((d, shot));
        }
    }
    best.map(|(_, shot)| shot)
}

fn snap_edge(app: &FilmcraftApp, layout: &Layout, ms: i64, ignore_id: &str, no_candidates: bool) -> (i64, Option<i64>) {
    let rate = app.session.sequence_rate();
    let Some(fps) = afif_time::Fps::new(u32::try_from(rate.num).unwrap_or(0), u32::try_from(rate.den).unwrap_or(0)) else {
        return (ms, None);
    };
    let grid = |v: i64| fps.frame_to_ms(fps.ms_to_frame(v));
    let snapped = grid(ms);
    if no_candidates || layout.pps <= 0.0 {
        return (snapped, None);
    }
    let tolerance_ms = (8_000.0 / layout.pps).max(1.0);
    let playhead = (app.session.playhead().seconds() * 1000.0) as i64;
    let mut candidates = vec![playhead];
    if !app.ui.review_panel.shots_stale
        && let Some(shot) = nearest_shot(&app.ui.review_panel.shots, snapped, tolerance_ms as i64)
    {
        candidates.insert(1, shot);
    }
    for a in &app.ui.review_panel.annotations {
        let id = a.get("id").and_then(Value::as_str).unwrap_or("");
        if id == ignore_id {
            continue;
        }
        if let Some(span) = a.get("span_ms").and_then(Value::as_array) {
            for v in span.iter().take(2).filter_map(Value::as_i64) {
                candidates.push(v);
            }
        }
    }
    let mut best: Option<(i64, i64)> = None;
    for c in candidates {
        let c = grid(c);
        let d = (snapped - c).abs();
        if d as f64 <= tolerance_ms && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map_or((snapped, None), |(_, c)| (c, Some(c)))
}

/// One machine hit, from `afif-library` (already masked) or from a clearly labelled synthetic load
/// test. Never carries matched text into the UI.
fn hit_spans(app: &FilmcraftApp) -> Vec<HitSpan> {
    let state = &app.ui.review_panel;
    if !state.debug_hits.is_empty() {
        return state.debug_hits.clone();
    }
    let Some(detail) = state.detail.as_deref() else { return Vec::new() };
    let refs: HashSet<String> =
        state.annotations.iter().filter_map(|a| a.get("evidence").and_then(Value::as_array)).flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let mut out = Vec::new();
    for layer in [&detail.hits, &detail.visual_hits] {
        let Some(layer) = layer.as_ref() else { continue };
        for g in &layer.groups {
            let (Some(start), Some(end), Some(id)) = (g.start_ms, g.end_ms, g.id.clone()) else { continue };
            out.push(HitSpan {
                id: id.clone(),
                start_ms: start,
                end_ms: end,
                tier: g.tier,
                timing: g.timing.clone(),
                timing_untrusted: g.timing_untrusted,
                restricted: g.restricted,
                annotated: refs.contains(&format!("hit:{id}")),
                row: 0,
            });
        }
    }
    // Two sub-rows are enough for the hits in one lane; the store's own overlap rules still own
    // annotation lanes. Touching spans share a row.
    out.sort_by_key(|h| h.start_ms);
    let mut ends = [i64::MIN, i64::MIN];
    for h in &mut out {
        let row = if h.start_ms >= ends[0] {
            0
        } else if h.start_ms >= ends[1] {
            1
        } else {
            0
        };
        h.row = row;
        ends[row] = h.end_ms.max(ends[row]);
    }
    out
}

/// Hits are coloured by **tier**: 1 green, 2 yellow, 3 danger, 4 playhead (all theme tokens).
fn tier_color(tier: Option<u8>, t: Tokens) -> Color32 {
    match tier {
        Some(1) => t.render_green,
        Some(2) => t.render_yellow,
        Some(3) => t.danger,
        Some(4) => t.playhead,
        _ => t.hot_text,
    }
}

fn snapped_x(app: &FilmcraftApp, layout: &Layout, ms: i64) -> f32 {
    let rate = app.session.sequence_rate();
    if let Some(frame) = crate::panels::review::frame_for_ms(rate, ms) {
        return layout.x_of(rate.tick_of(frame));
    }
    layout.content.min.x + ((ms as f64 / 1000.0 - layout.scroll) * layout.pps) as f32
}

fn hit_rect(app: &FilmcraftApp, layout: &Layout, y: f32, hit: &HitSpan, min_width: f32) -> Option<Rect> {
    let x0 = snapped_x(app, layout, hit.start_ms).max(layout.content.min.x);
    if x0 >= layout.content.max.x {
        return None; // culled before the second frame conversion
    }
    let x1 = snapped_x(app, layout, hit.end_ms).min(layout.content.max.x);
    if x1 <= layout.content.min.x {
        return None;
    }
    let x1 = (x1 + min_width.min(layout.content.max.x - x0)).min(layout.content.max.x);
    if x1 <= x0 {
        return None;
    }
    let top = y + 2.0 + (hit.row % 2) as f32 * (HIT_LANE_H / 2.0);
    let rect = Rect::from_min_max(pos2(x0, top), pos2(x1, (y + HIT_LANE_H - 2.0).min(top + HIT_LANE_H / 2.0)));
    (rect.height() > 0.0).then_some(rect)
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
        for slug in all_topic_slugs() {
            if !lanes.iter().any(|l| l.slug == slug) {
                lanes.push(Lane {
                    slug: slug.to_string(),
                    category: slug.split('.').next().unwrap_or(slug).to_string(),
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
    if delta_y == 0.0 {
        return false;
    }
    let (_, lane_band, _, _) = split(band);
    if !lane_band.contains(pointer) {
        return false;
    }
    let lanes = lanes(app);
    let total = lanes.len() as f32 * LANE_H;
    let max = (total - lane_band.height()).max(0.0);
    if max <= 0.0 {
        return false;
    }
    let scroll = &mut app.ui.review_panel.lane_scroll;
    *scroll = (*scroll + delta_y).clamp(0.0, max);
    true
}

/// Paint the hit lane and the annotation lanes.
pub(crate) fn paint(app: &mut FilmcraftApp, painter: &egui::Painter, layout: &Layout, whole: Rect, t: Tokens) {
    if whole.height() <= 0.0 {
        return;
    }
    let (hit_band, band, wave_band, _shot_band) = split(whole);
    paint_hits(app, painter, layout, hit_band, t);
    paint_wave(app, painter, layout, wave_band, t);
    // Shots lane disabled (owner request): to bring it back, uncomment this call, the
    // `interact_shots` call in `interact`, and restore SHOT_H in `band_height`/`split`.
    // paint_shots(app, painter, layout, _shot_band, t);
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
    let hovered_handle = app.tl.review_hover_handle.clone();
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
            let preview = app.tl.review_drag.as_ref().filter(|d| d.id == span.id).map(|d| Span {
                id: span.id.clone(),
                slug: span.slug.clone(),
                start_ms: d.preview[0],
                end_ms: d.preview[1],
            });
            let shown = preview.as_ref().unwrap_or(span);
            let Some(rect) = span_rect(layout, y, lane, shown, 4.0) else { continue };
            let state = states.iter().find(|(id, _)| id == &span.id).map(|(_, s)| s.as_str()).unwrap_or("draft");
            let color = state_color(state, t);
            let is_selected = selected.as_deref() == Some(span.id.as_str());
            spans_clipped.rect_filled(rect, 3.0, color.gamma_multiply(if is_selected { 1.0 } else { 0.7 }));
            spans_clipped.rect_stroke(rect, 3.0, Stroke::new(if is_selected { 2.0 } else { 1.0 }, color), StrokeKind::Inside);
            if rect.width() > 34.0 {
                spans_clipped.text(rect.min + vec2(4.0, 1.0), Align2::LEFT_TOP, &label, Tokens::ui(10.0), t.text);
            }
            if let Some(btn) = player_button_rect(rect) {
                crate::icons::paint(&spans_clipped, btn.shrink(1.5), crate::icons::Icon::PlayAt, t.text);
            }
            let grips = is_selected || hovered_handle.as_ref().is_some_and(|(id, _)| id == &span.id);
            if grips && rect.width() >= 12.0 {
                let (start_handle, end_handle) = handle_rects(rect);
                let h = rect.height() * 0.6;
                for grip in [start_handle, end_handle] {
                    let x = grip.center().x;
                    for dx in [-1.0_f32, 1.0] {
                        let x = x + dx;
                        spans_clipped.line_segment([pos2(x, rect.center().y - h / 2.0), pos2(x, rect.center().y + h / 2.0)], Stroke::new(1.0, t.text));
                    }
                }
            }
        }
    }

    clipped.rect_stroke(band, 0.0, Stroke::new(1.0, t.separator), StrokeKind::Inside);
}

/// The machine-hit lane. Segment timing is drawn as an outlined, hatched span: it can be up to a
/// minute wide and is not safe to mute. Restricted groups are never labelled. A hit that already
/// has an annotation gets a solid accent bar at its left edge.
fn paint_hits(app: &mut FilmcraftApp, painter: &egui::Painter, layout: &Layout, band: Rect, t: Tokens) {
    let clipped = painter.with_clip_rect(Rect::from_min_max(pos2(band.min.x, band.min.y), pos2(layout.content.max.x, band.max.y)));
    let spans_clipped = painter.with_clip_rect(band.intersect(layout.content));
    clipped.rect_filled(band, 0.0, t.tl_track_bg_alt);
    clipped.line_segment([pos2(band.min.x, band.max.y - 0.5), pos2(band.max.x, band.max.y - 0.5)], Stroke::new(1.0, t.separator));
    let synthetic = !app.ui.review_panel.debug_hits.is_empty();
    let lane_text = if synthetic { "Hits · SYNTHETIC LOAD TEST" } else { "Hits" };
    clipped.text(pos2(band.min.x + 6.0, band.min.y + 3.0), Align2::LEFT_TOP, lane_text, Tokens::ui(10.0), if synthetic { t.danger } else { t.text_dim });
    app.auto.add("timeline.hits.lane", band, lane_text);
    let selected = app.ui.review_panel.selected_hit.as_deref();
    for hit in hit_spans(app) {
        let Some(rect) = hit_rect(app, layout, band.min.y, &hit, 4.0) else { continue };
        let color = tier_color(hit.tier, t);
        let segment = hit.timing.as_deref() == Some("segment") || hit.timing_untrusted;
        if segment {
            // Outline + hatch, never a solid fill: a segment is not a safe mute range.
            spans_clipped.rect_filled(rect, 2.0, t.panel_bg);
            spans_clipped.rect_stroke(rect, 2.0, Stroke::new(1.5, color), StrokeKind::Inside);
            for x in (rect.min.x as i32..rect.max.x as i32).step_by(6) {
                let x = x as f32;
                spans_clipped.line_segment([pos2(x, rect.max.y), pos2((x + 4.0).min(rect.max.x), rect.min.y)], Stroke::new(1.0, color.gamma_multiply(0.6)));
            }
        } else {
            spans_clipped.rect_filled(rect, 2.0, color.gamma_multiply(if selected == Some(hit.id.as_str()) { 1.0 } else { 0.65 }));
            spans_clipped.rect_stroke(rect, 2.0, Stroke::new(1.0, color), StrokeKind::Inside);
        }
        if hit.annotated {
            spans_clipped.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, t.accent);
        }
        if !hit.restricted && rect.width() > 34.0 {
            spans_clipped.text(rect.min + vec2(4.0, 1.0), Align2::LEFT_TOP, &hit.id, Tokens::ui(10.0), t.text);
        }
    }
}

/// The waveform from `review/preview/peaks.json`. Missing peaks draw nothing (the Review panel
/// says why). Real peaks can exceed 1.0; values at or above 1.0 fill the band and are not invented
/// or renormalised against an arbitrary maximum.
fn paint_wave(app: &mut FilmcraftApp, painter: &egui::Painter, layout: &Layout, band: Rect, t: Tokens) {
    if band.height() <= 0.0 {
        return;
    }
    let Some(peaks) = app.ui.review_panel.detail.as_ref().and_then(|d| d.peaks.as_ref()) else { return };
    let Some(duration) = peaks.duration_ms.filter(|d| *d > 0) else { return };
    if peaks.values.is_empty() {
        return;
    }
    let clipped = painter.with_clip_rect(band.intersect(layout.content));
    let mid = band.center().y;
    let half = band.height() / 2.0 - 2.0;
    clipped.line_segment([pos2(band.min.x, mid), pos2(band.max.x, mid)], Stroke::new(1.0, t.plot_grid));
    let x_from = band.min.x.max(layout.content.min.x);
    let x_to = band.max.x.min(layout.content.max.x);
    let n = peaks.values.len() as f64;
    for x in (x_from.floor() as i32..x_to.ceil() as i32).step_by(1) {
        let xf = x as f32;
        let time_a = layout.tick_at(xf.max(layout.content.min.x)).seconds() * 1000.0;
        let time_b = layout.tick_at((xf + 1.0).min(layout.content.max.x)).seconds() * 1000.0;
        let a = (time_a / duration as f64 * n).floor().max(0.0) as usize;
        let b = (time_b / duration as f64 * n).ceil().max(0.0) as usize;
        if a >= peaks.values.len() {
            break;
        }
        let b = b.min(peaks.values.len());
        if b <= a {
            continue;
        }
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for v in &peaks.values[a..b] {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
        if !lo.is_finite() {
            continue;
        }
        let y_hi = mid - (hi.min(1.0) * half);
        let y_lo = mid - (lo.min(1.0) * half);
        clipped.line_segment([pos2(xf, y_hi), pos2(xf, y_lo.max(y_hi))], Stroke::new(1.0, t.accent));
    }
    app.auto.add("timeline.review.waveform", band, "Waveform");
}

/// Indices of the sorted shot starts that fall inside `[from_ms, to_ms]`. An inverted window is empty.
fn cuts_in(shots: &[i64], from_ms: i64, to_ms: i64) -> std::ops::Range<usize> {
    let a = shots.partition_point(|ms| *ms < from_ms);
    let b = shots.partition_point(|ms| *ms <= to_ms).max(a);
    a..b
}

/// The shot starts on screen with their index in the full list. Only these are looked at each
/// frame, so the cost follows what is visible, not the number of shots in the cut.
fn visible_shots(app: &FilmcraftApp, layout: &Layout) -> Vec<(usize, i64)> {
    let shots = &app.ui.review_panel.shots;
    if shots.is_empty() {
        return Vec::new();
    }
    let from = (layout.tick_at(layout.content.min.x).seconds() * 1000.0) as i64 - 1000;
    let to = (layout.tick_at(layout.content.max.x).seconds() * 1000.0) as i64 + 1000;
    let range = cuts_in(shots, from, to);
    let first = range.start;
    shots.get(range).unwrap_or_default().iter().enumerate().map(|(i, ms)| (first + i, *ms)).collect()
}

/// The shot starts to draw and to make clickable: frame-snapped like every other lane (WC1), and
/// thinned so that two ticks are never closer than 3 px. Zooming in brings the thinned ones back.
fn shot_ticks(app: &FilmcraftApp, layout: &Layout) -> Vec<(usize, i64, f32)> {
    let mut out = Vec::new();
    let mut last = f32::NEG_INFINITY;
    for (index, ms) in visible_shots(app, layout) {
        let x = snapped_x(app, layout, ms);
        if x < layout.content.min.x || x > layout.content.max.x || x - last < 3.0 {
            continue;
        }
        last = x;
        out.push((index, ms, x));
    }
    out
}

/// The shots strip: one tick at the first frame of each new shot. A scan that is stale (the proxy
/// changed) draws nothing and says so in the label. Kept intact while the lane is commented out
/// (see `paint`); the `allow` goes away when it is re-enabled.
#[allow(dead_code)]
fn paint_shots(app: &mut FilmcraftApp, painter: &egui::Painter, layout: &Layout, band: Rect, t: Tokens) {
    if band.height() <= 0.0 {
        return;
    }
    let label = if app.ui.review_panel.shots_stale { tl!("Shots · stale") } else { tl!("Shots") };
    let clipped = painter.with_clip_rect(Rect::from_min_max(band.min, pos2(layout.content.max.x, band.max.y)));
    clipped.rect_filled(band, 0.0, t.tl_track_bg);
    clipped.line_segment([pos2(band.min.x, band.max.y - 0.5), pos2(band.max.x, band.max.y - 0.5)], Stroke::new(1.0, t.separator));
    clipped.text(pos2(band.min.x + 6.0, band.min.y + 2.0), Align2::LEFT_TOP, label, Tokens::ui(9.0), t.text_dim);
    let ticks = painter.with_clip_rect(band.intersect(layout.content));
    for (_, _, x) in shot_ticks(app, layout) {
        ticks.line_segment([pos2(x, band.min.y + 2.0), pos2(x, band.max.y - 2.0)], Stroke::new(1.5, t.text_dim));
    }
    app.auto.add("timeline.shots.lane", band, label);
}

/// A click on a shot start seeks to that frame, through the same frame-accurate rule as every other
/// lane. Registered after the Timeline's own interaction so the tick wins its few pixels. Kept
/// intact while the lane is commented out (see `paint`).
#[allow(dead_code)]
fn interact_shots(app: &mut FilmcraftApp, ui: &mut egui::Ui, layout: &Layout, band: Rect) {
    if band.height() <= 0.0 {
        return;
    }
    let area = band.intersect(layout.content);
    for (index, ms, x) in shot_ticks(app, layout) {
        let rect = Rect::from_min_max(pos2(x - 2.0, area.min.y), pos2(x + 2.0, area.max.y)).intersect(area);
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            continue;
        }
        let id = format!("timeline.shots.cut.{index}");
        let time = afif_time::format_timecode_ms(ms);
        let response =
            ui.interact(rect, egui::Id::unique(&id), Sense::click()).on_hover_text(tlf!("Shot {n} starts at {time}", n = index + 2, time = time.clone()));
        app.auto.add_response(&id, &response, &time);
        if response.clicked() {
            crate::panels::review::seek_ms(app, ms);
        }
    }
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
pub(crate) fn interact(app: &mut FilmcraftApp, ui: &mut egui::Ui, layout: &Layout, whole: Rect) {
    if whole.height() <= 0.0 {
        return;
    }
    let (hit_band, band, _, _shot_band) = split(whole);
    app.tl.review_hover_handle = None;
    if crate::framework::escape_pressed(ui.ctx())
        && let Some(drag) = app.tl.review_drag.as_mut()
    {
        drag.cancelled = true;
        drag.preview = drag.original;
        app.tl.review_snap_x = None;
    }
    // A press anywhere disarms the handle; a handle click or drag start below arms it again.
    if ui.ctx().input(|i| i.pointer.any_pressed()) {
        app.ui.review_panel.edge_armed = false;
    }
    for hit in hit_spans(app) {
        let Some(rect) = hit_rect(app, layout, hit_band.min.y, &hit, 0.0) else { continue };
        let id = format!("timeline.hits.span.{id}", id = hit.id);
        let response = ui.interact(rect, egui::Id::unique(&id), Sense::click()).on_hover_text(hit_hover_text(&hit));
        app.auto.add_response(&id, &response, &hit.id);
        if response.clicked() {
            app.ui.review_panel.selected_hit = Some(hit.id.clone());
            app.ui.review_panel.selected_annotation = None;
            // A lane click selects the row too, so Make annotation is one click away.
            if let Some(index) = crate::panels::review::hit_row_index(app.ui.review_panel.detail.as_deref(), app.ui.review_panel.tab, &hit.id) {
                app.ui.review_panel.selected = Some(index);
            }
            crate::panels::review::seek_ms(app, hit.start_ms);
        }
    }
    // Shots lane disabled (owner request), see `paint`.
    // interact_shots(app, ui, layout, _shot_band);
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
                crate::panels::review::select_annotation(&mut app.ui.review_panel, &span.id);
                crate::panels::review::seek_ms(app, span.start_ms);
            }

            // Two handles stay inside the span's own rect, so they cannot steal a neighbour's click.
            // They are registered after the body and win their own point.
            let (start_handle, end_handle) = handle_rects(rect);
            for (edge, hrect) in [(Edge::Start, start_handle), (Edge::End, end_handle)] {
                let hid = format!("{id}.{}", edge.as_str());
                let h = ui
                    .interact(hrect, egui::Id::unique(&hid), Sense::click_and_drag())
                    .on_hover_text(tl!("Drag to retime. Arrow keys nudge one frame, Shift ten."));
                app.auto.add_response(&hid, &h, &format!("{label} {} handle", edge.as_str()));
                if h.hovered() || h.dragged() {
                    app.tl.review_hover_handle = Some((span.id.clone(), edge));
                }
                if h.clicked() || h.drag_started() {
                    crate::panels::review::arm_edge(&mut app.ui.review_panel, &span.id, edge.as_str());
                }
                if h.drag_started() {
                    let pointer_ms = (layout.tick_at(ui.ctx().pointer_hover_pos().map_or(rect.center().x, |p| p.x)).seconds() * 1000.0) as i64;
                    let edge_ms = if edge == Edge::Start { span.start_ms } else { span.end_ms };
                    app.tl.review_drag = Some(ReviewDrag {
                        id: span.id.clone(),
                        edge,
                        original: [span.start_ms, span.end_ms],
                        preview: [span.start_ms, span.end_ms],
                        grab_ms: edge_ms.saturating_sub(pointer_ms),
                        cancelled: false,
                    });
                }
                if h.dragged() {
                    let pointer_ms = (layout.tick_at(ui.ctx().pointer_hover_pos().map_or(rect.center().x, |p| p.x)).seconds() * 1000.0) as i64;
                    let no_candidates = ui.ctx().input(|i| i.modifiers.shift);
                    let raw = app.tl.review_drag.as_ref().map_or(pointer_ms, |d| pointer_ms.saturating_add(d.grab_ms));
                    let (ms, snap) = snap_edge(app, layout, raw, &span.id, no_candidates);
                    app.tl.review_snap_x = snap.map(|s| layout.x_of(filmcraft_time::Tick::from_seconds_f64(s as f64 / 1000.0)));
                    if let Some(drag) = app.tl.review_drag.as_mut() {
                        let [start, end] = drag.original;
                        drag.preview = if drag.edge == Edge::Start { [ms.min(end - 1), end] } else { [start, ms.max(start + 1)] };
                    }
                }
                let stopped = h.drag_stopped();
                if stopped && let Some(drag) = app.tl.review_drag.take() {
                    app.tl.review_snap_x = None;
                    if !drag.cancelled {
                        let [start, end] = drag.preview;
                        let cut_dir = app.ui.review_panel.cut_path.trim().to_string();
                        let result =
                            app.session.execute("review.setSpan", serde_json::json!({"cutDir": cut_dir, "id": drag.id, "start_ms": start, "end_ms": end}));
                        match result {
                            Ok(_) => {
                                let mut review = std::mem::take(&mut app.ui.review_panel);
                                crate::panels::review::refresh_annotations(app, &mut review);
                                app.ui.review_panel = review;
                            }
                            Err(e) => app.ui.status = e.to_string(),
                        }
                    }
                }
            }
            // Warnwatch's play-at button, just past the span: seek here in the Export Player.
            // Registered last within the span, so it wins its own point over neighbours.
            if let Some(btn_rect) = player_button_rect(rect) {
                let pid = format!("{id}.openPlayer");
                let p = ui.interact(btn_rect, egui::Id::unique(&pid), Sense::click()).on_hover_text(tl!("Open in Player at this annotation"));
                app.auto.add_response(&pid, &p, tl!("Open in Player at this annotation"));
                if p.clicked() {
                    crate::panels::review::select_annotation(&mut app.ui.review_panel, &span.id);
                    crate::panels::review::open_player_at(app, span.start_ms);
                }
            }
        }
    }
    if app.tl.review_hover_handle.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_hover_text_asks_for_make_annotation_on_a_machine_hit() {
        let hit = HitSpan { annotated: false, ..Default::default() };
        assert!(hit_hover_text(&hit).contains("Make annotation"), "{}", hit_hover_text(&hit));
    }

    #[test]
    fn hit_hover_text_names_annotated_hits_already_annotated() {
        let hit = HitSpan { annotated: true, ..Default::default() };
        assert_eq!(hit_hover_text(&hit), "Already annotated");
    }

    #[test]
    fn nearest_shot_is_binary_searched_and_tolerance_bounded() {
        assert_eq!(nearest_shot(&[], 1_000, 100), None);
        assert_eq!(nearest_shot(&[1_000, 2_000], 1_000, 100), Some(1_000));
        assert_eq!(nearest_shot(&[1_000, 2_000], 1_400, 500), Some(1_000));
        assert_eq!(nearest_shot(&[1_000, 2_000], 1_600, 500), Some(2_000));
        assert_eq!(nearest_shot(&[1_000, 2_000], 1_500, 100), None);
        assert_eq!(nearest_shot(&[1_000, 2_000], 950, 100), Some(1_000));
        assert_eq!(nearest_shot(&[1_000, 2_000], 3_000, 100), None);
        assert_eq!(nearest_shot(&[1_000, 2_000], 2_000, 0), Some(2_000));
        assert_eq!(nearest_shot(&[1_000, 2_000], 1_999, 0), None);
    }

    #[test]
    fn handle_rects_stay_inside_the_span_without_overlapping() {
        for width in [100.0_f32, 10.0, 2.0] {
            let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(width, 9.0));
            let (start, end) = handle_rects(rect);
            let expected = HANDLE_HIT_W.min(width / 2.0);
            assert_eq!(start.width(), expected, "start width at {width}");
            assert_eq!(end.width(), expected, "end width at {width}");
            assert!(start.min.x >= rect.min.x && start.max.x <= rect.max.x, "start inside at {width}");
            assert!(end.min.x >= rect.min.x && end.max.x <= rect.max.x, "end inside at {width}");
            assert!(start.max.x <= end.min.x, "handles do not overlap at {width}");
        }
    }

    #[test]
    fn arrows_nudge_only_while_a_handle_is_armed() {
        use crate::panels::review::{State, arm_edge, arrows_nudge, select_annotation};
        let mut s = State::default();
        assert!(!arrows_nudge(&s), "nothing selected: arrows step the playhead");
        arm_edge(&mut s, "a1", "end");
        assert!(arrows_nudge(&s), "a clicked handle captures the arrows");
        select_annotation(&mut s, "a2");
        assert!(!arrows_nudge(&s), "selecting any annotation releases them");
        assert_eq!(s.selected_edge.as_deref(), Some("end"), "the remembered edge only picks which end brackets move");
        arm_edge(&mut s, "a2", "start");
        s.edge_armed = false; // what a press elsewhere does
        assert!(!arrows_nudge(&s));
        s.edge_armed = true;
        s.selected_annotation = None;
        assert!(!arrows_nudge(&s), "no selection: nothing to nudge");
    }

    #[test]
    fn only_the_shot_starts_on_screen_are_selected() {
        let shots = [500_i64, 1_000, 2_000, 2_000, 9_000, 20_000];
        let range = cuts_in(&shots, 1_000, 9_000);
        assert!(shots[range.clone()].iter().all(|ms| (1_000..=9_000).contains(ms)));
        assert_eq!(range.len(), shots.iter().filter(|ms| (1_000..=9_000).contains(*ms)).count(), "none inside the window is dropped");
        assert!(cuts_in(&shots, 30_000, 40_000).is_empty());
        assert!(cuts_in(&shots, 5, 1).is_empty(), "an inverted window selects nothing");
        assert!(cuts_in(&[], 0, 10).is_empty());
    }

    #[test]
    fn the_review_bands_tile_the_area_in_order_without_overlap() {
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 200.0));
        let (hits, lanes, wave, shots) = split(whole);
        assert_eq!((hits.min.y, shots.max.y), (whole.min.y, whole.max.y));
        assert!(hits.max.y <= lanes.min.y && lanes.max.y <= wave.min.y && wave.max.y <= shots.min.y);
        // The Shots lane is commented out: zero-height band, waveform keeps its full height.
        assert_eq!((wave.height(), shots.height()), (WAVE_H, 0.0));
        // An area too small for every band never gives a band a negative height.
        let tiny = split(Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 10.0)));
        assert!([tiny.0, tiny.1, tiny.2, tiny.3].iter().all(|r| r.height() >= 0.0));
    }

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

    #[test]
    fn all_lane_topics_include_the_nine_human_only_ones() {
        let all = afif_taxonomy::topics();
        assert_eq!(all.len(), 43);
        assert_eq!(all_topic_slugs().count(), 43, "the lane renderer must not filter the taxonomy");
        assert_eq!(all.iter().filter(|t| t.v1).count(), 34, "D14's v1 scope is smaller than the table");
        let human_only: Vec<&str> = all.iter().filter(|t| !t.v1).map(|t| t.slug).collect();
        assert_eq!(
            human_only,
            [
                "themes.eating_disorders",
                "themes.mental_health",
                "themes.addiction",
                "themes.reproductive_health",
                "themes.war_terror",
                "themes.discrimination",
                "sensory.loud_noise",
                "sensory.motion",
                "sensory.gross_out",
            ]
        );
        for slug in human_only {
            assert!(all_topic_slugs().any(|s| s == slug), "{slug} must have a lane");
        }
    }
}
