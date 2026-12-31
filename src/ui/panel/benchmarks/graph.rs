//! Interactive historical line/area chart for Benchmarks & Commodities, painted directly with
//! `egui::Painter`. Supports horizon selector (`1M..10Y | All`), hover crosshair with exact date,
//! value & % change from start, and multi-series normalized `%` comparison overlay.

use super::table::format_day;
use super::{BenchmarksEvent, BenchmarksView, MAX_OVERLAYS};
use crate::i18n::tr;
use crate::model::panel::benchmarks::math::{self, format_pct};
use crate::model::panel::benchmarks::{
    BenchmarksSnapshot, DataPoint, Horizon, RowState, SeriesRow, series_by_id,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::theme;
use eframe::egui::{
    self, Color32, Margin, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

/// Distinct data colors for overlay comparison lines (data colors only — never chrome accent).
fn overlay_color(index: usize) -> Color32 {
    match index {
        0 => theme::text_primary(),
        1 => theme::up(),
        2 => kit::ORANGE,
        _ => Color32::from_rgb(168, 85, 247),
    }
}

pub(super) fn show(
    ui: &mut Ui,
    view: &mut BenchmarksView,
    snapshot: &BenchmarksSnapshot,
    visible_rows: &[&SeriesRow],
    events: &mut Vec<BenchmarksEvent>,
) {
    let Some(primary_row) = snapshot
        .row(view.selected_id)
        .or_else(|| visible_rows.first().copied())
    else {
        ui.centered_and_justified(|ui| {
            ui.label(kit::text(
                tr!("Select a series to view its historical chart."),
                size::BODY,
                MEDIUM,
                theme::text_secondary(),
            ));
        });
        return;
    };

    let series = primary_row.series;
    let history = snapshot.history(series.id);

    // 1. Chart Header (Title, Badges, Compare % & Open chart buttons — pure wrapped flow so
    // narrow widths never overlap badges with action buttons).
    egui::Frame::new()
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 5.0);
                ui.label(kit::text(
                    series.name,
                    size::HEADLINE,
                    SEMIBOLD,
                    theme::text_primary(),
                ));
                kit::status_badge(ui, series.short_code, Tone::Neutral);
                kit::status_badge(ui, series.cadence.label(), Tone::Neutral);

                // Compare (%) overlay picker using `kit::fitted_menu`
                let can_add = view.overlays.len() < MAX_OVERLAYS;
                let cmp_label = tr!("Compare %");
                let candidates: Vec<&SeriesRow> = visible_rows
                    .iter()
                    .copied()
                    .filter(|r| {
                        r.series.id != series.id
                            && snapshot.history(r.series.id).is_some_and(|h| !h.is_empty())
                    })
                    .collect();
                if !candidates.is_empty() {
                    let btn = kit::sheet_button(
                        ui,
                        cmp_label,
                        false,
                        can_add || !view.overlays.is_empty(),
                    );
                    let labels: Vec<&str> = candidates.iter().map(|r| r.series.name).collect();
                    kit::fitted_menu(
                        ui,
                        &btn,
                        egui::RectAlign::BOTTOM_END,
                        &labels,
                        |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    for cand in &candidates {
                                        let active = view.overlays.contains(&cand.series.id);
                                        if kit::menu_item_marked(
                                            ui,
                                            Icon::Check,
                                            cand.series.name,
                                            active,
                                        ) {
                                            view.toggle_overlay(cand.series.id);
                                            ui.close();
                                        }
                                    }
                                });
                        },
                    );
                }

                if let Some(symbol) = series.chart_symbol
                    && kit::sheet_button(ui, tr!("Open chart"), false, true).clicked()
                {
                    events.push(BenchmarksEvent::OpenChart {
                        symbol,
                        name: series.name,
                    });
                }
            });

            ui.add_space(4.0);

            // Latest price + active horizon delta + attribution
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 4.0);
                if let Some(val) = primary_row.latest {
                    ui.label(kit::text(
                        &series.format_value(val),
                        size::TITLE2,
                        SEMIBOLD,
                        theme::text_primary(),
                    ));
                    ui.label(kit::text(
                        series.unit,
                        size::CAPTION + 0.5,
                        REGULAR,
                        theme::text_secondary(),
                    ));
                }
                let period_pct = history.and_then(|h| {
                    let sliced = math::slice_for_horizon(h, view.graph_horizon);
                    let first = sliced.first()?.value;
                    let last = sliced.last()?.value;
                    math::pct_change(first, last)
                });
                if let Some(pct) = period_pct {
                    let color = if pct > 0.05 {
                        theme::up()
                    } else if pct < -0.05 {
                        theme::down()
                    } else {
                        theme::text_secondary()
                    };
                    let delta_lbl = format!("{} ({})", format_pct(Some(pct)), view.graph_horizon.label());
                    ui.label(kit::text(&delta_lbl, size::BODY, SEMIBOLD, color));
                }
                let updated = primary_row
                    .updated_day
                    .map(format_day)
                    .unwrap_or_else(|| "—".to_owned());
                let meta = format!("{} · {}", series.source.source_name(), updated);
                ui.label(kit::text(&meta, size::CAPTION, REGULAR, theme::text_tertiary()));
            });

            if !series.why_watched.is_empty() {
                ui.add_space(3.0);
                ui.add(
                    egui::Label::new(kit::text(
                        series.why_watched,
                        size::CAPTION,
                        REGULAR,
                        theme::text_secondary(),
                    ))
                    .wrap(),
                );
            }

            ui.add_space(8.0);

            // Horizon selector (`1M | 3M | 6M | 1Y | 3Y | 5Y | 7Y | 10Y | All`)
            let compact_horizons = ui.available_width() < 420.0;
            if compact_horizons {
                kit::segmented(
                    ui,
                    ui.scope_id().with("benchmarks-graph-horizon-compact"),
                    &[
                        (Horizon::M1, "1M"),
                        (Horizon::M6, "6M"),
                        (Horizon::Y1, "1Y"),
                        (Horizon::Y5, "5Y"),
                        (Horizon::Y10, "10Y"),
                        (Horizon::All, "All"),
                    ],
                    &mut view.graph_horizon,
                );
            } else {
                kit::segmented(
                    ui,
                    ui.scope_id().with("benchmarks-graph-horizon"),
                    &[
                        (Horizon::M1, "1M"),
                        (Horizon::M3, "3M"),
                        (Horizon::M6, "6M"),
                        (Horizon::Y1, "1Y"),
                        (Horizon::Y3, "3Y"),
                        (Horizon::Y5, "5Y"),
                        (Horizon::Y7, "7Y"),
                        (Horizon::Y10, "10Y"),
                        (Horizon::All, "All"),
                    ],
                    &mut view.graph_horizon,
                );
            }

            // Active overlay comparison legend chips
            if !view.overlays.is_empty() {
                ui.add_space(6.0);
                let mut remove_id: Option<&'static str> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    ui.label(kit::text(
                        tr!("Normalized %:"),
                        size::CAPTION,
                        MEDIUM,
                        theme::text_secondary(),
                    ));
                    legend_chip(ui, series.short_code, overlay_color(0), false);
                    for (idx, &ov_id) in view.overlays.iter().enumerate() {
                        if let Some(ov_s) = series_by_id(ov_id)
                            && legend_chip(ui, ov_s.short_code, overlay_color(idx + 1), true)
                                .clicked()
                        {
                            remove_id = Some(ov_id);
                        }
                    }
                });
                if let Some(rem) = remove_id {
                    view.overlays.retain(|&x| x != rem);
                }
            }
        });

    kit::divider(ui);

    // 2. Plot area (handles KeyRequired / Loading / Error / Empty cleanly)
    let plot_outer = ui.available_rect_before_wrap();
    if plot_outer.height() < 60.0 || plot_outer.width() < 80.0 {
        return;
    }

    match &primary_row.state {
        RowState::KeyRequired(provider) => {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    ui.label(kit::text(
                        tr!("Optional API key required"),
                        size::HEADLINE,
                        SEMIBOLD,
                        theme::text_primary(),
                    ));
                    ui.add_space(4.0);
                    ui.label(kit::text(
                        provider.description(),
                        size::CAPTION + 0.5,
                        REGULAR,
                        theme::text_secondary(),
                    ));
                    ui.add_space(10.0);
                    if kit::sheet_button(ui, tr!("Configure key"), true, true).clicked() {
                        view.show_keys_drawer = true;
                        view.show_hidden_drawer = false;
                    }
                });
            });
            return;
        }
        RowState::Loading if history.is_none() => {
            ui.centered_and_justified(|ui| {
                kit::loading::message(ui, plot_outer, tr!("Loading historical series…"));
            });
            return;
        }
        RowState::Error(msg) if history.is_none() => {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    ui.label(kit::text(
                        tr!("Could not load series"),
                        size::BODY,
                        SEMIBOLD,
                        theme::text_primary(),
                    ));
                    ui.add_space(4.0);
                    ui.label(kit::text(msg, size::CAPTION, REGULAR, theme::text_secondary()));
                    ui.add_space(8.0);
                    if kit::sheet_button(ui, tr!("Retry"), false, true).clicked() {
                        events.push(BenchmarksEvent::Refresh(vec![series.id]));
                    }
                });
            });
            return;
        }
        _ => {}
    }

    let Some(hist) = history.filter(|h| h.points.len() >= 2) else {
        ui.centered_and_justified(|ui| {
            ui.label(kit::text(
                tr!("No historical data available yet."),
                size::BODY,
                MEDIUM,
                theme::text_secondary(),
            ));
        });
        return;
    };

    // Determine whether we're in single-series raw value mode or multi-series normalized `%` mode.
    let active_overlays: Vec<(&'static str, &'static str, Vec<DataPoint>)> = view
        .overlays
        .iter()
        .filter_map(|&ov_id| {
            let ov_series = series_by_id(ov_id)?;
            let ov_hist = snapshot.history(ov_id)?;
            let norm = math::normalize_to_pct(
                ov_series.id,
                ov_series.short_code,
                ov_hist,
                view.graph_horizon,
            )?;
            Some((ov_series.id, ov_series.short_code, norm.points))
        })
        .collect();

    let normalized_mode = !active_overlays.is_empty();

    let primary_pts: Vec<DataPoint> = if normalized_mode {
        math::normalize_to_pct(series.id, series.short_code, hist, view.graph_horizon)
            .map(|n| n.points)
            .unwrap_or_default()
    } else {
        math::slice_for_horizon(hist, view.graph_horizon)
    };
    if primary_pts.len() < 2 {
        return;
    }

    // Compute global X (day) and Y (value or %) bounds.
    let mut min_day = primary_pts.first().unwrap().day;
    let mut max_day = primary_pts.last().unwrap().day;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for pt in &primary_pts {
        min_y = min_y.min(pt.value);
        max_y = max_y.max(pt.value);
    }
    for (_, _, pts) in &active_overlays {
        if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
            min_day = min_day.min(first.day);
            max_day = max_day.max(last.day);
        }
        for pt in pts {
            min_y = min_y.min(pt.value);
            max_y = max_y.max(pt.value);
        }
    }
    if !min_y.is_finite() || !max_y.is_finite() {
        return;
    }
    if normalized_mode {
        min_y = min_y.min(0.0);
        max_y = max_y.max(0.0);
    }
    let y_pad = ((max_y - min_y).abs() * 0.08).max(1e-4);
    let y_lo = min_y - y_pad;
    let y_hi = max_y + y_pad;
    let day_span = (max_day - min_day).max(1) as f64;
    let y_span = (y_hi - y_lo).max(1e-6);

    let y_axis_w = 64.0;
    let x_axis_h = 24.0;
    let plot_rect = Rect::from_min_max(
        pos2(plot_outer.left() + 12.0, plot_outer.top() + 10.0),
        pos2(
            (plot_outer.right() - y_axis_w).max(plot_outer.left() + 60.0),
            (plot_outer.bottom() - x_axis_h).max(plot_outer.top() + 40.0),
        ),
    );

    let resp = ui.interact(
        plot_rect,
        ui.scope_id().with("benchmarks-plot-area"),
        Sense::hover(),
    );

    let to_screen = |day: i64, val: f64| -> Pos2 {
        let fx = ((day - min_day) as f64 / day_span).clamp(0.0, 1.0) as f32;
        let fy = ((val - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        pos2(
            plot_rect.left() + fx * plot_rect.width(),
            plot_rect.bottom() - fy * plot_rect.height(),
        )
    };

    let painter = ui.painter();

    // Horizontal Y-axis gridlines & labels
    let grid_ticks = 4;
    for i in 0..=grid_ticks {
        let frac = i as f64 / grid_ticks as f64;
        let val = y_lo + frac * y_span;
        let py = plot_rect.bottom() - (frac as f32) * plot_rect.height();
        painter.hline(
            plot_rect.x_range(),
            py,
            Stroke::new(1.0, theme::ink(16)),
        );
        let label = if normalized_mode {
            format_pct(Some(val))
        } else {
            series.format_value(val)
        };
        let g = kit::galley(
            ui,
            &label,
            size::CAPTION - 0.5,
            REGULAR,
            theme::text_tertiary(),
            y_axis_w - 6.0,
        );
        painter.galley(
            pos2(plot_rect.right() + 6.0, py - g.size().y * 0.5),
            g,
            theme::text_tertiary(),
        );
    }

    // Zero baseline in normalized % comparison mode
    if normalized_mode {
        let zero_y = to_screen(min_day, 0.0).y;
        painter.hline(
            plot_rect.x_range(),
            zero_y,
            Stroke::new(1.0, theme::text_tertiary()),
        );
    }

    // X-axis date ticks
    let x_ticks = (plot_rect.width() / 110.0).floor().clamp(2.0, 6.0) as usize;
    for i in 0..=x_ticks {
        let frac = i as f64 / x_ticks as f64;
        let day = min_day + (frac * day_span).round() as i64;
        let px = plot_rect.left() + (frac as f32) * plot_rect.width();
        let label = format_day(day);
        let g = kit::galley(
            ui,
            &label,
            size::CAPTION - 0.5,
            REGULAR,
            theme::text_tertiary(),
            96.0,
        );
        let tx = (px - g.size().x * 0.5)
            .clamp(plot_rect.left(), (plot_rect.right() - g.size().x).max(plot_rect.left()));
        painter.galley(pos2(tx, plot_rect.bottom() + 5.0), g, theme::text_tertiary());
    }

    // Primary series area fill (single-series mode) + crisp line
    let primary_screen: Vec<Pos2> = primary_pts
        .iter()
        .map(|p| to_screen(p.day, p.value))
        .collect();
    let line_color = if normalized_mode {
        overlay_color(0)
    } else {
        let rising = primary_pts.last().unwrap().value >= primary_pts.first().unwrap().value;
        if rising { theme::up() } else { theme::down() }
    };

    if !normalized_mode && primary_screen.len() >= 2 {
        let mut mesh = egui::Mesh::default();
        let fill_top = theme::with_alpha(line_color, 0.14);
        let fill_bot = theme::with_alpha(line_color, 0.01);
        for (i, &p) in primary_screen.iter().enumerate() {
            let base = pos2(p.x, plot_rect.bottom());
            let idx = (i * 2) as u32;
            mesh.colored_vertex(p, fill_top);
            mesh.colored_vertex(base, fill_bot);
            if i + 1 < primary_screen.len() {
                mesh.add_triangle(idx, idx + 1, idx + 2);
                mesh.add_triangle(idx + 1, idx + 3, idx + 2);
            }
        }
        painter.add(Shape::mesh(mesh));
    }
    painter.add(Shape::line(primary_screen.clone(), Stroke::new(1.8, line_color)));

    // Overlaid normalized comparison series
    for (idx, (_, _, pts)) in active_overlays.iter().enumerate() {
        let sc: Vec<Pos2> = pts.iter().map(|p| to_screen(p.day, p.value)).collect();
        if sc.len() >= 2 {
            painter.add(Shape::line(sc, Stroke::new(1.6, overlay_color(idx + 1))));
        }
    }

    // Hover Crosshair + Floating Tooltip Card
    if let Some(pointer) = resp.hover_pos()
        && plot_rect.contains(pointer)
    {
        let frac_x = ((pointer.x - plot_rect.left()) / plot_rect.width().max(1.0)).clamp(0.0, 1.0);
        let hover_day = min_day + (frac_x as f64 * day_span).round() as i64;
        if let Some(pt) = nearest_point(&primary_pts, hover_day) {
            let sp = to_screen(pt.day, pt.value);
            painter.vline(
                sp.x,
                plot_rect.y_range(),
                Stroke::new(1.0, theme::with_alpha(theme::text_secondary(), 0.5)),
            );
            painter.hline(
                plot_rect.x_range(),
                sp.y,
                Stroke::new(1.0, theme::with_alpha(theme::text_secondary(), 0.35)),
            );
            painter.circle_filled(sp, 3.8, line_color);
            painter.circle_stroke(sp, 3.8, Stroke::new(1.5, theme::background()));

            let start_val = primary_pts.first().unwrap().value;
            let mut lines: Vec<(String, Color32)> = vec![(format_day(pt.day), theme::text_secondary())];
            if normalized_mode {
                lines.push((
                    format!("{}  {}", series.short_code, format_pct(Some(pt.value))),
                    overlay_color(0),
                ));
                for (idx, (_, code, pts)) in active_overlays.iter().enumerate() {
                    if let Some(opt) = nearest_point(pts, pt.day) {
                        lines.push((
                            format!("{code}  {}", format_pct(Some(opt.value))),
                            overlay_color(idx + 1),
                        ));
                    }
                }
            } else {
                let pct = math::pct_change(start_val, pt.value);
                lines.push((
                    format!(
                        "{} {}  ({})",
                        series.format_value(pt.value),
                        series.unit,
                        format_pct(pct)
                    ),
                    theme::text_primary(),
                ));
            }
            paint_tooltip(ui, plot_rect, sp, &lines);
        }
    }
}

fn nearest_point(points: &[DataPoint], target_day: i64) -> Option<DataPoint> {
    if points.is_empty() {
        return None;
    }
    let idx = points.partition_point(|p| p.day < target_day);
    let left = idx.checked_sub(1).map(|i| points[i]);
    let right = points.get(idx).copied();
    match (left, right) {
        (Some(a), Some(b)) => {
            if (target_day - a.day).abs() <= (b.day - target_day).abs() {
                Some(a)
            } else {
                Some(b)
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn paint_tooltip(ui: &Ui, plot_rect: Rect, anchor: Pos2, lines: &[(String, Color32)]) {
    let galleys: Vec<_> = lines
        .iter()
        .enumerate()
        .map(|(i, (text, color))| {
            (
                kit::galley(
                    ui,
                    text,
                    size::CAPTION,
                    if i == 0 { REGULAR } else { SEMIBOLD },
                    *color,
                    220.0,
                ),
                *color,
            )
        })
        .collect();
    let max_w = galleys
        .iter()
        .map(|(g, _)| g.size().x)
        .fold(0.0_f32, f32::max);
    let total_h: f32 = galleys.iter().map(|(g, _)| g.size().y + 3.0).sum();
    let box_size = vec2(max_w + 18.0, total_h + 10.0);
    let mut left = anchor.x + 12.0;
    if left + box_size.x > plot_rect.right() - 4.0 {
        left = (anchor.x - box_size.x - 12.0).max(plot_rect.left() + 4.0);
    }
    let top = (anchor.y - box_size.y * 0.5)
        .clamp(plot_rect.top() + 4.0, (plot_rect.bottom() - box_size.y - 4.0).max(plot_rect.top() + 4.0));
    let tip_rect = Rect::from_min_size(pos2(left, top), box_size);
    let painter = ui.painter();
    painter.rect_filled(tip_rect, 6.0, kit::menu_fill());
    painter.rect_stroke(
        tip_rect,
        6.0,
        Stroke::new(1.0, theme::card_border(true)),
        StrokeKind::Inside,
    );
    let mut y = tip_rect.top() + 6.0;
    for (g, color) in galleys {
        let h = g.size().y;
        painter.galley(pos2(tip_rect.left() + 9.0, y), g, color);
        y += h + 3.0;
    }
}

fn legend_chip(ui: &mut Ui, label: &str, dot: Color32, removable: bool) -> egui::Response {
    let galley = kit::galley(ui, label, size::CAPTION, MEDIUM, theme::text_primary(), 120.0);
    let w = galley.size().x + if removable { 32.0 } else { 20.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    let resp = ui
        .interact(
            rect,
            ui.scope_id().with(("ov-chip", label)),
            if removable { Sense::click() } else { Sense::hover() },
        )
        .on_hover_cursor(if removable {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        });
    ui.painter()
        .rect_filled(rect, 5.0, theme::card_fill(removable && resp.hovered()));
    ui.painter().rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0, theme::card_border(removable && resp.hovered())),
        StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(pos2(rect.left() + 8.0, rect.center().y), 3.2, dot);
    ui.painter().galley(
        pos2(rect.left() + 15.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme::text_primary(),
    );
    if removable {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(rect.right() - 9.0, rect.center().y), Vec2::splat(9.5)),
            Icon::Xmark,
            theme::text_secondary(),
        );
    }
    resp
}
