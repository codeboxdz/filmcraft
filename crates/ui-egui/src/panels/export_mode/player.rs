//! The Player view inside Export: Warnwatch's player screen, living in the Export page.
//!
//! It is the Export preview (`preview_picture` + `preview_controls`) expanded, with three
//! additions: the profile plan's merged skip/mute/patch bands (`review.applyPlan`, the same
//! plan the Patches & Apply panel lists) over a mini timeline of the sequence's clips, and the
//! profile-rules sidebar with the plan totals. Playback applies the plan here — but only here:
//! `advance_playback` skips cut ranges in Export mode solely in this view, so the settings
//! preview keeps its plain bounded transport. Toggling Apply profile is the Review panel's
//! toggle (`review.setApply` on the open cut); nothing here edits the timeline.
//!
//! Automation ids: `export.player.applyToggle`, `export.player.summary`,
//! `export.player.bands`, `export.player.band.<skip|mute|patch>.<i>`, `export.player.timeline`,
//! `export.player.noCut`, the editable profile grouped by category —
//! `export.player.category.<cat>`, `export.player.category.<cat>.addPrefix`,
//! `export.player.rule.<i>.topic|kind|severity|action|delete` (kind/action items are
//! `…kind.<ignore|warn|always>` / `…action.<skip|mute|patch|blur|none>`), `export.player.rule.add`
//! — plus the shared `export.preview.*` transport and `export.button` / `export.sendToQueue`
//! (only one view is drawn at a time).

use super::preview::{preview_controls, preview_picture};
use super::{CUSTOM, Color32, Rect, Sense, active_export_job, export_params, is_export_busy, json, pos2, vec2};
use egui::Align2;
use filmcraft_time::Tick;
use serde_json::Value;

use crate::FilmcraftApp;

/// Where `t` falls across `[lo, hi]`, clamped to the strip. A degenerate range maps to 0.
fn fraction(t: Tick, lo: Tick, hi: Tick) -> f32 {
    let span = hi.0.saturating_sub(lo.0);
    if span <= 0 {
        return 0.0;
    }
    ((t.0.saturating_sub(lo.0) as f64) / span as f64).clamp(0.0, 1.0) as f32
}

fn fmt_ms(ms: i64) -> String {
    let s = (ms.div_euclid(60_000), ms.rem_euclid(60_000) / 1_000);
    format!("{:02}:{:02}", s.0, s.1)
}

fn fmt_span(start_ms: i64, end_ms: i64) -> String {
    format!("{}–{}", fmt_ms(start_ms), fmt_ms(end_ms))
}

/// Millisecond plan ranges as sequence ticks (the plan is cut-relative ms; the sequence the
/// cut opened as plays those same milliseconds).
fn ms_tick(ms: i64) -> Tick {
    Tick::from_seconds_f64(ms as f64 / 1_000.0)
}

/// Seek the Export preview (bounded to the export range), like its scrubber does.
fn seek(app: &mut FilmcraftApp, ui: &egui::Ui, tick: Tick) {
    let rate = app.session.sequence_rate();
    let frame = rate.frame_at(tick);
    if let Err(e) = crate::menus::invoke(app, ui.ctx(), "export.preview.seek", json!({"frame": frame})) {
        app.ui.status = e;
    }
}

pub(super) fn player_column(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, seq_id: filmcraft_engine::project::ItemId) {
    let t = app.tokens;
    let Some(q) = app.session.active_sequence().cloned() else { return };
    let rate = q.settings.frame_rate;

    // Refresh the open cut's plan exactly as the Review panels do, then snapshot what we draw
    // with so the shared review state can go back untouched by the drawing below.
    let (plan, profile, apply_on, cut_path) = {
        let mut state = std::mem::take(&mut app.ui.review_panel);
        crate::panels::review::refresh_apply(app, &mut state);
        // The profile is a global preference, not per-cut: with no cut open `refresh_apply`
        // returns early, so read it directly — the sidebar's rule editor works either way.
        let profile = state.apply_profile.clone().or_else(|| app.session.execute("review.profile", json!({})).ok().and_then(|v| v.get("profile").cloned()));
        let snapshot = (state.apply_plan.clone(), profile, state.apply_on, state.cut_path.trim().to_string());
        app.ui.review_panel = state;
        snapshot
    };
    let has_cut = !cut_path.is_empty();

    // Layout: monitor + transport + bands + mini timeline on the left, profile sidebar right.
    let sidebar_w = if rect.width() >= 760.0 { (rect.width() * 0.3).clamp(240.0, 380.0) } else { 0.0 };
    let main = Rect::from_min_max(rect.min, pos2(rect.max.x - sidebar_w, rect.max.y));
    let side = Rect::from_min_max(pos2(main.max.x + 8.0, rect.min.y), rect.max);
    ui.painter().rect_filled(main, t.radius, t.panel_bg);
    if sidebar_w > 0.0 {
        ui.painter().rect_filled(side, t.radius, t.panel_bg);
    }

    let (first, last) = super::preview_bounds(app).unwrap_or((0, 0));
    let lo = rate.tick_of(first);
    let hi = rate.tick_of(last.saturating_add(1)).max(lo + rate.frame_duration());

    // Monitor (the expanded Export preview picture).
    let r = app.ui.export.settings.resolve(q.settings.width, q.settings.height, rate, q.settings.sample_rate);
    let pic_area = Rect::from_min_size(main.min + vec2(14.0, 14.0), vec2(main.width() - 28.0, (main.height() * 0.5).max(160.0)));
    let pic = crate::panels::monitor::fit(pic_area, r.width as f32, r.height as f32);
    preview_picture(app, ui, pic, seq_id);

    // Transport: the Export preview's own controls (same ids as the settings view), plus the
    // Player's coarse ±2s steps under them — frame steps are too fine for judging a cut.
    let transport = Rect::from_min_max(pos2(main.min.x + 14.0, pic_area.max.y + 6.0), pos2(main.max.x - 14.0, (pic_area.max.y + 124.0).min(main.max.y)));
    let mut transport_ui = ui.new_child(egui::UiBuilder::new().max_rect(transport));
    preview_controls(app, &mut transport_ui);
    transport_ui.horizontal(|ui| {
        for (id, label) in [("export.preview.back2s", tl!("Back 2 seconds")), ("export.preview.forward2s", tl!("Forward 2 seconds"))] {
            let resp = ui.button(if id.ends_with("back2s") { "−2s" } else { "+2s" });
            app.auto.add_response(id, &resp, label);
            if resp.clicked()
                && let Err(e) = crate::menus::invoke(app, ui.ctx(), id, json!({}))
            {
                app.ui.status = e;
            }
        }
        let r = ui.label(egui::RichText::new(tl!("Coarse steps for judging the applied plan.")).color(t.text_dim).size(12.0));
        app.auto.add_response("export.player.seekHint", &r, tl!("Coarse steps for judging the applied plan."));
    });

    // Plan bands over the export range.
    let bands = Rect::from_min_max(pos2(main.min.x + 14.0, transport.max.y + 4.0), pos2(main.max.x - 14.0, (transport.max.y + 34.0).min(main.max.y)));
    draw_bands(app, ui, bands, lo, hi, plan.as_ref(), has_cut);

    // Mini timeline: the sequence's clips on their tracks, playhead aligned with the bands.
    // Its height follows the rows actually drawn (≤2 video + ≤2 audio) instead of taking the
    // rest of the panel.
    let track_rows = q.video_tracks.len().min(2) + q.audio_tracks.len().min(2);
    let timeline_h = if track_rows == 0 { 40.0 } else { 8.0 + (track_rows as f32) * 30.0 };
    let timeline = Rect::from_min_max(pos2(bands.min.x, bands.max.y + 8.0), pos2(bands.max.x, (bands.max.y + 8.0 + timeline_h).min(main.max.y - 14.0)));
    draw_timeline(app, ui, timeline, lo, hi, &q);

    if sidebar_w > 0.0 {
        draw_sidebar(app, ui, side, plan.as_ref(), profile.as_ref(), apply_on, &cut_path);
    }
}

/// Width of the timeline's track-name gutter. The bands, the clip lanes and the playhead all
/// share the span after it, so a band and the clips under it line up exactly.
const LANE_LABEL_W: f32 = 64.0;

fn lane_rect(rect: Rect) -> Rect {
    Rect::from_min_max(pos2(rect.min.x + LANE_LABEL_W, rect.min.y), pos2(rect.max.x - 6.0, rect.max.y))
}

/// The merged plan bands: red skips, amber mutes, violet patches, positioned over the export
/// range and clickable to seek. With no open cut (or no plan yet) the strip says so.
fn draw_bands(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, lo: Tick, hi: Tick, plan: Option<&Value>, has_cut: bool) {
    let t = app.tokens;
    ui.painter().rect_filled(rect, 4.0, t.field_bg);
    let rect = lane_rect(rect);
    let Some(plan) = plan else {
        let label = if has_cut { tl!("Building the profile plan…") } else { tl!("Open a cut in Library or Review to see its profile plan.") };
        let resp = ui.interact(rect, egui::Id::unique("export-player-bands"), Sense::hover());
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, crate::theme::Tokens::ui(12.0), t.text_dim);
        app.auto.add_response(if has_cut { "export.player.bands" } else { "export.player.noCut" }, &resp, label);
        return;
    };
    let mut bands: Vec<(&'static str, i64, i64, Color32)> = Vec::new();
    for range in plan["skips"].as_array().cloned().unwrap_or_default() {
        if let (Some(s), Some(e)) = (range.get(0).and_then(Value::as_i64), range.get(1).and_then(Value::as_i64)) {
            bands.push(("skip", s, e, t.danger));
        }
    }
    for range in plan["mutes"].as_array().cloned().unwrap_or_default() {
        if let (Some(s), Some(e)) = (range.get(0).and_then(Value::as_i64), range.get(1).and_then(Value::as_i64)) {
            bands.push(("mute", s, e, t.render_yellow));
        }
    }
    for patch in plan["patches"].as_array().cloned().unwrap_or_default() {
        if let (Some(s), Some(e)) = (patch["startMs"].as_i64(), patch["endMs"].as_i64()) {
            bands.push(("patch", s, e, t.accent));
        }
    }
    if bands.is_empty() {
        let label = tl!("Nothing to skip or mute under this profile.");
        let resp = ui.interact(rect, egui::Id::unique("export-player-bands"), Sense::hover());
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, crate::theme::Tokens::ui(12.0), t.text_dim);
        app.auto.add_response("export.player.bands", &resp, label);
        return;
    }
    let (mut n_skip, mut n_mute, mut n_patch) = (0, 0, 0);
    for (kind, start_ms, end_ms, color) in &bands {
        let i = match *kind {
            "skip" => {
                let i = n_skip;
                n_skip += 1;
                i
            }
            "mute" => {
                let i = n_mute;
                n_mute += 1;
                i
            }
            _ => {
                let i = n_patch;
                n_patch += 1;
                i
            }
        };
        let x0 = rect.min.x + fraction(ms_tick(*start_ms), lo, hi) * rect.width();
        let x1 = rect.min.x + fraction(ms_tick(*end_ms), lo, hi) * rect.width();
        let band = Rect::from_min_max(pos2(x0 + 1.0, rect.min.y + 3.0), pos2(x1.max(x0 + 3.0) - 1.0, rect.max.y - 3.0));
        ui.painter().rect_filled(band, 3.0, *color);
        let label = format!("{kind} {}", fmt_span(*start_ms, *end_ms));
        if rect.width() > 520.0 && band.width() > 110.0 {
            ui.painter().text(band.center(), Align2::CENTER_CENTER, &label, crate::theme::Tokens::ui(11.0), Color32::WHITE);
        }
        let resp = ui.interact(band, egui::Id::unique(("export-player-band", i, kind)), Sense::click());
        app.auto.add_response(&format!("export.player.band.{kind}.{i}"), &resp, &label);
        if resp.clicked() {
            seek(app, ui, ms_tick(*start_ms));
        }
    }
}

/// A compact read-only timeline: up to two video rows and two audio rows of the sequence's
/// clips, the plan bands' playhead alignment, and click-to-seek within the export range.
fn draw_timeline(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, lo: Tick, hi: Tick, q: &filmcraft_engine::project::Sequence) {
    let t = app.tokens;
    ui.painter().rect_filled(rect, 4.0, t.field_bg);
    let row_h = 26.0;
    let mut y = rect.min.y + 4.0;
    let mut rows: Vec<(&[filmcraft_engine::project::TrackItem], Color32, &str)> = Vec::new();
    for track in q.video_tracks.iter().take(2) {
        rows.push((&track.items, t.accent, &track.name));
    }
    for track in q.audio_tracks.iter().take(2) {
        rows.push((&track.items, t.render_yellow, &track.name));
    }
    for (items, color, name) in &rows {
        if y + row_h > rect.max.y {
            break;
        }
        ui.painter().text(pos2(rect.min.x + 6.0, y + row_h / 2.0), Align2::LEFT_CENTER, *name, crate::theme::Tokens::ui(11.0), t.text_dim);
        let lane = Rect::from_min_max(pos2(rect.min.x + LANE_LABEL_W, y), pos2(rect.max.x - 6.0, y + row_h));
        // Items map over the same range fraction as the bands above (lane-local).
        for item in items.iter() {
            let x0 = lane.min.x + fraction(item.start, lo, hi) * lane.width();
            let x1 = lane.min.x + fraction(item.end(), lo, hi) * lane.width();
            if x1 > lane.min.x && x0 < lane.max.x {
                let clip = Rect::from_min_max(pos2(x0.max(lane.min.x) + 1.0, y + 3.0), pos2(x1.min(lane.max.x) - 1.0, y + row_h - 3.0));
                ui.painter().rect_filled(clip, 3.0, *color);
            }
        }
        y += row_h + 4.0;
    }
    if rows.is_empty() {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, tl!("No clips on this sequence."), crate::theme::Tokens::ui(12.0), t.text_dim);
    }
    let lane = lane_rect(rect);
    let playhead = lane.min.x + fraction(app.session.playhead(), lo, hi) * lane.width();
    ui.painter().line_segment([pos2(playhead, rect.min.y + 2.0), pos2(playhead, rect.max.y - 2.0)], egui::Stroke::new(2.0, t.danger));
    let resp = ui.interact(rect, egui::Id::unique("export-player-timeline"), Sense::click());
    app.auto.add_response("export.player.timeline", &resp, tl!("Player timeline"));
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let f = ((pos.x - lane.min.x) / lane.width().max(1.0)).clamp(0.0, 1.0);
        seek(app, ui, Tick(lo.0 + (f as f64 * (hi.0 - lo.0).max(0) as f64) as i64));
    }
}

/// One editable profile rule: its topic, then a kind menu (`ignore`/`warn`/`always`), a
/// severity drag, an action menu (`skip`/`mute`/`patch`/`blur`/`none`) and a delete button —
/// Warnwatch's three dropdowns per topic. Edits land in `rules[i]` and mark the profile dirty;
/// the caller sends it back whole through `review.profileSet` (see [`profile_edited`]).
fn rule_controls(app: &mut FilmcraftApp, ui: &mut egui::Ui, rules: &mut [Value], i: usize, dirty: &mut bool, remove: &mut Option<usize>) {
    let Some(rule) = rules.get(i).cloned() else { return };
    let topic = rule["topic"].as_str().unwrap_or("").to_string();
    let topic_label = if topic.ends_with('.') { format!("{topic} all topics") } else { topic.clone() };
    let r = ui.label(&topic_label);
    app.auto.add_response(&format!("export.player.rule.{i}.topic"), &r, &topic_label);
    ui.horizontal(|ui| {
        // When the rule applies.
        let kind = rule["rule"].as_str().unwrap_or("warn").to_string();
        let mut chosen_kind: Option<String> = None;
        let kind_menu = ui.menu_button(&kind, |ui| {
            for k in ["ignore", "warn", "always"] {
                let resp = ui.button(k);
                app.auto.add_response(&format!("export.player.rule.{i}.kind.{k}"), &resp, k);
                if resp.clicked() {
                    chosen_kind = Some(k.to_string());
                    ui.close();
                }
            }
        });
        app.auto.add_response(&format!("export.player.rule.{i}.kind"), &kind_menu.response, tl!("When the rule applies"));
        if let Some(k) = chosen_kind {
            rules[i]["rule"] = json!(k);
            *dirty = true;
        }
        // From which severity.
        let mut sev = rule["min_severity"].as_u64().unwrap_or(1) as i64;
        let v = ui.add(egui::DragValue::new(&mut sev).range(1..=4).prefix("≥"));
        app.auto.add_response(&format!("export.player.rule.{i}.severity"), &v, tl!("Minimum severity"));
        if v.changed() {
            rules[i]["min_severity"] = json!(sev);
            *dirty = true;
        }
        // What happens then.
        let action = rule["action"].as_str().unwrap_or("mute").to_string();
        let mut chosen_action: Option<String> = None;
        let action_menu = ui.menu_button(&action, |ui| {
            for a in ["skip", "mute", "patch", "blur", "none"] {
                let resp = ui.button(a);
                app.auto.add_response(&format!("export.player.rule.{i}.action.{a}"), &resp, a);
                if resp.clicked() {
                    chosen_action = Some(a.to_string());
                    ui.close();
                }
            }
        });
        app.auto.add_response(&format!("export.player.rule.{i}.action"), &action_menu.response, tl!("Action"));
        if let Some(a) = chosen_action {
            rules[i]["action"] = json!(a);
            *dirty = true;
        }
        let del = ui.button("×");
        app.auto.add_response(&format!("export.player.rule.{i}.delete"), &del, tl!("Delete rule"));
        if del.clicked() {
            *remove = Some(i);
        }
    });
}

/// Send an edited profile to the engine (`review.profileSet` clears any stored plan), then
/// re-apply when the toggle is on and rebuild what the sidebar/bands show — the Review
/// panel's `apply_profile_changed`, driven from here.
fn profile_edited(app: &mut FilmcraftApp, profile: &Value, apply_on: bool, cut_path: &str) {
    match app.session.execute("review.profileSet", json!({"profile": profile})) {
        Ok(_) => {
            let mut state = std::mem::take(&mut app.ui.review_panel);
            state.apply_profile = Some(profile.clone());
            state.apply_fingerprint.clear();
            if apply_on && !cut_path.is_empty() {
                let _ = app.session.execute("review.setApply", json!({"cutDir": cut_path, "on": true}));
            }
            crate::panels::review::refresh_apply(app, &mut state);
            app.ui.review_panel = state;
        }
        Err(e) => app.ui.status = e.to_string(),
    }
}

/// The sidebar: Apply profile toggle, plan totals, the editable profile (grouped by category),
/// and the Export / Send to Queue buttons (the settings view's own, duplicated here).
fn draw_sidebar(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, plan: Option<&Value>, profile: Option<&Value>, apply_on: bool, cut_path: &str) {
    let t = app.tokens;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(14.0)));
    let mut clicked_export = false;
    let mut clicked_queue = false;
    let mut edited_profile: Option<Value> = None;
    egui::ScrollArea::vertical().id_salt("export-player-side").auto_shrink([false, false]).show(&mut child, |ui| {
        let can_apply = !cut_path.is_empty();
        let toggle =
            ui.add_enabled(can_apply, egui::Button::new(if apply_on { format!("✓ {}", tl!("Apply profile")) } else { tl!("Apply profile").to_string() }));
        app.auto.add_response("export.player.applyToggle", &toggle, tl!("Apply profile during playback"));
        if toggle.clicked() {
            let on = !apply_on;
            match app.session.execute("review.setApply", json!({"cutDir": cut_path, "on": on})) {
                Ok(_) => {
                    let mut state = std::mem::take(&mut app.ui.review_panel);
                    state.apply_on = on;
                    app.ui.review_panel = state;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if let Some(plan) = plan {
            let secs = |key: &str| plan[key].as_i64().unwrap_or(0) as f64 / 1_000.0;
            let skips = plan["skips"].as_array().map_or(0, Vec::len);
            let mutes = plan["mutes"].as_array().map_or(0, Vec::len);
            let patches = plan["patches"].as_array().map_or(0, Vec::len);
            let summary = tlf!(
                "Removed {removed}s ({skips} cuts) · Muted {muted}s ({mutes}) · {patches} patches",
                removed = format!("{:.1}", secs("removedMs")),
                muted = format!("{:.1}", secs("mutedMs")),
                skips = skips,
                mutes = mutes,
                patches = patches
            )
            .to_string();
            let r = ui.label(&summary);
            app.auto.add_response("export.player.summary", &r, &summary);
            for (key, label) in [("removedMs", "Removed"), ("mutedMs", "Muted"), ("patchedMs", "Patched")] {
                let text = format!("{label}: {:.1}s", secs(key));
                let r = ui.label(egui::RichText::new(&text).color(t.text_dim));
                app.auto.add_response(&format!("export.player.{key}"), &r, &text);
            }
            if skips + mutes + patches == 0 {
                let r = ui.label(egui::RichText::new(tl!("Nothing to skip or mute under this profile.")).color(t.text_dim));
                app.auto.add_response("export.player.empty", &r, tl!("Apply plan"));
            }
        } else if can_apply {
            ui.label(egui::RichText::new(tl!("Building the profile plan…")).color(t.text_dim));
        } else {
            let r = ui.label(egui::RichText::new(tl!("Open a cut to see its profile plan and rules.")).color(t.text_dim));
            app.auto.add_response("export.player.noCutNote", &r, tl!("Open a cut to see its profile plan and rules."));
        }
        if let Some(profile) = profile {
            ui.add_space(8.0);
            let name = profile["name"].as_str().unwrap_or("custom").to_string();
            let r = ui.label(tlf!("Profile: {name}", name = &name));
            app.auto.add_response("export.player.profile", &r, tl!("Player profile"));
            let mut rules: Vec<Value> = profile["rules"].as_array().cloned().unwrap_or_default();
            let mut dirty = false;
            let mut remove: Option<usize> = None;
            // Group the rules by category (the topic slug's first segment), in the order the
            // categories first appear — Warnwatch's player groups them the same way. Expanding
            // one shows its category-prefix rule (or the button that adds one) and its topics.
            let mut categories: Vec<String> = Vec::new();
            for rule in &rules {
                let cat = rule["topic"].as_str().unwrap_or("").split('.').next().unwrap_or("").to_string();
                if !cat.is_empty() && !categories.contains(&cat) {
                    categories.push(cat);
                }
            }
            for cat in &categories {
                let own: Vec<usize> = rules
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r["topic"].as_str().is_some_and(|tp| !tp.ends_with('.') && tp.split('.').next() == Some(cat.as_str())))
                    .map(|(i, _)| i)
                    .collect();
                let prefix = rules.iter().position(|r| r["topic"].as_str() == Some(format!("{cat}.").as_str()));
                let header_text = match prefix {
                    Some(pi) => format!(
                        "{cat} · {} ≥{} → {} · {} own",
                        rules[pi]["rule"].as_str().unwrap_or("warn"),
                        rules[pi]["min_severity"].as_u64().unwrap_or(1),
                        rules[pi]["action"].as_str().unwrap_or("none"),
                        own.len()
                    ),
                    None => format!("{cat} · {} rules", own.len()),
                };
                let header = egui::CollapsingHeader::new(header_text).id_salt(("export-player-category", cat.clone())).default_open(false).show(ui, |ui| {
                    match prefix {
                        Some(pi) => {
                            ui.label(egui::RichText::new(tlf!("{cat} · all topics", cat = cat)).strong());
                            rule_controls(app, ui, &mut rules, pi, &mut dirty, &mut remove);
                        }
                        None => {
                            let add = ui.button(tlf!("Add a {cat}. rule (all topics)", cat = cat));
                            app.auto.add_response(&format!("export.player.category.{cat}.addPrefix"), &add, tl!("Add a category rule for all topics"));
                            if add.clicked() {
                                rules.push(json!({"topic": format!("{cat}."), "rule": "warn", "min_severity": 1, "action": "mute"}));
                                dirty = true;
                            }
                        }
                    }
                    for &i in &own {
                        rule_controls(app, ui, &mut rules, i, &mut dirty, &mut remove);
                    }
                });
                app.auto.add_response(&format!("export.player.category.{cat}"), &header.header_response, tl!("Profile category"));
            }
            if let Some(i) = remove {
                if i < rules.len() {
                    rules.remove(i);
                }
                dirty = true;
            }
            let mut add_topic: Option<String> = None;
            let add_menu = ui.menu_button(tl!("Add rule"), |ui| {
                for topic in afif_taxonomy::topics() {
                    if ui.button(topic.label_en).clicked() {
                        add_topic = Some(topic.slug.to_string());
                        ui.close();
                    }
                }
            });
            app.auto.add_response("export.player.rule.add", &add_menu.response, tl!("Add profile rule"));
            if let Some(slug) = add_topic {
                rules.push(json!({"topic": slug, "rule": "warn", "min_severity": 1, "action": "mute"}));
                dirty = true;
            }
            if dirty {
                edited_profile = Some(json!({"name": name, "rules": rules}));
            }
        }
        ui.add_space(10.0);
        let busy = is_export_busy(app);
        let export_btn = ui.add_enabled(!busy, egui::Button::new(tl!("Export")));
        app.auto.add_response("export.button", &export_btn, tl!("Export"));
        clicked_export = export_btn.clicked();
        let queue_btn = ui.add_enabled(!busy, egui::Button::new(tl!("Send to Queue")));
        app.auto.add_response("export.sendToQueue", &queue_btn, tl!("Send to Queue"));
        clicked_queue = queue_btn.clicked();
    });
    if let Some(profile) = edited_profile {
        profile_edited(app, &profile, apply_on, cut_path);
    }
    if clicked_export {
        if let Some(job) = active_export_job(app) {
            job.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        } else {
            match app.session.execute("file.exportMedia", export_params(app)) {
                Ok(v) => app.ui.status = tlf!("Exporting {path}", path = v["path"].as_str().unwrap_or("")),
                Err(e) => app.ui.status = e.to_string(),
            }
        }
    }
    if clicked_queue {
        let mut p = export_params(app);
        if app.ui.export.preset != CUSTOM {
            p["preset"] = json!(app.ui.export.preset);
        }
        match app.session.execute("export.queue.add", p) {
            Ok(_) => app.ui.status = tl!("Added to the export queue").into(),
            Err(e) => app.ui.status = e.to_string(),
        }
    }
}

#[cfg(test)]
mod player_tests {
    use super::*;

    #[test]
    fn fraction_clamps_to_the_range_and_tolerates_degenerate_ranges() {
        let lo = Tick::from_seconds_f64(10.0);
        let hi = Tick::from_seconds_f64(20.0);
        assert_eq!(fraction(lo, lo, hi), 0.0);
        assert_eq!(fraction(hi, lo, hi), 1.0);
        assert!((fraction(Tick::from_seconds_f64(15.0), lo, hi) - 0.5).abs() < 0.001);
        assert_eq!(fraction(Tick::ZERO, lo, hi), 0.0, "before the range clamps to its start");
        assert_eq!(fraction(hi + Tick::from_seconds_f64(5.0), lo, hi), 1.0, "after the range clamps to its end");
        assert_eq!(fraction(lo, lo, lo), 0.0, "a degenerate range never divides by zero");
    }

    #[test]
    fn plan_ms_convert_to_ticks_and_spans() {
        assert_eq!(ms_tick(1_000), Tick::from_seconds_f64(1.0));
        assert_eq!(fmt_span(61_000, 122_500), "01:01–02:02");
    }
}
