//! Sortable Benchmarks & Commodities table with multi-horizon evolution columns (`7D..10Y | All`),
//! inline sparklines, cadence badges, source attribution, optional-key gating, and row actions.

use super::{BenchmarksEvent, BenchmarksView};
use crate::i18n::{datetime, tr};
use crate::model::panel::benchmarks::math::format_pct;
use crate::model::panel::benchmarks::{
    BenchmarksSnapshot, Horizon, RowState, SeriesRow, SortColumn, ViewMode,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::theme;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

const HEADER_H: f32 = 28.0;
const ROW_H: f32 = 42.0;
const SPARK_W: f32 = 64.0;
const LAST_W: f32 = 104.0;
const HORIZON_W: f32 = 58.0;
const ACTIONS_W: f32 = 66.0;
const MIN_NAME_W: f32 = 176.0;
/// Breathing room for the vertical scrollbar so right-edge row actions never clip.
const SCROLLBAR_PAD: f32 = 14.0;

/// Chooses the largest curated set of evolution horizons that fits cleanly inside `avail_w`
/// without horizontal overflow or right-edge clipping (wide `Table` keeps all 10 horizons).
fn visible_horizons_for_width(
    avail_w: f32,
    in_split: bool,
    show_spark: bool,
    show_actions: bool,
) -> &'static [Horizon] {
    let fixed = MIN_NAME_W
        + LAST_W
        + if show_spark { SPARK_W } else { 0.0 }
        + if show_actions { ACTIONS_W } else { 0.0 }
        + SCROLLBAR_PAD;
    let remaining = (avail_w - fixed).max(0.0);
    let max_cols = (remaining / HORIZON_W).floor() as usize;

    if !in_split && max_cols >= 10 {
        &Horizon::ALL
    } else if max_cols >= 8 {
        &[
            Horizon::D7,
            Horizon::M1,
            Horizon::M3,
            Horizon::Y1,
            Horizon::Y3,
            Horizon::Y5,
            Horizon::Y10,
            Horizon::All,
        ]
    } else if max_cols >= 5 {
        &[Horizon::D7, Horizon::M1, Horizon::Y1, Horizon::Y5, Horizon::Y10]
    } else if max_cols >= 3 {
        &[Horizon::M1, Horizon::Y1, Horizon::Y5]
    } else if max_cols >= 2 {
        &[Horizon::M1, Horizon::Y1]
    } else if max_cols >= 1 {
        &[Horizon::Y1]
    } else {
        &[]
    }
}

pub(super) fn show(
    ui: &mut Ui,
    view: &mut BenchmarksView,
    snapshot: &BenchmarksSnapshot,
    rows: &[&SeriesRow],
    in_split: bool,
    events: &mut Vec<BenchmarksEvent>,
) {
    if rows.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(32.0);
                ui.label(kit::text(
                    tr!("No benchmarks match your current filter."),
                    size::BODY,
                    MEDIUM,
                    theme::text_secondary(),
                ));
                if snapshot.prefs.hidden_series_count(crate::model::panel::benchmarks::CATALOG) > 0
                {
                    ui.add_space(8.0);
                    if kit::sheet_button(ui, tr!("Manage items"), false, true).clicked() {
                        view.show_hidden_drawer = true;
                    }
                }
            });
        });
        return;
    }

    let avail_w = ui.available_width().max(260.0);
    let show_spark = avail_w >= 430.0;
    let show_actions = avail_w >= 390.0;
    let horizons = visible_horizons_for_width(avail_w, in_split, show_spark, show_actions);

    let fixed_w = LAST_W
        + if show_spark { SPARK_W } else { 0.0 }
        + horizons.len() as f32 * HORIZON_W
        + if show_actions { ACTIONS_W } else { 0.0 };
    let usable_w = (avail_w - SCROLLBAR_PAD).max(246.0);
    let name_w = (usable_w - fixed_w).max(MIN_NAME_W);
    let total_w = (name_w + fixed_w).max(usable_w);

    egui::ScrollArea::horizontal()
        .id_salt("benchmarks-table-hscroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(total_w);
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            // Column Header Row
            let (hdr_rect, _) = ui.allocate_exact_size(vec2(total_w, HEADER_H), Sense::hover());
            ui.painter()
                .rect_filled(hdr_rect, 0.0, theme::card_fill(false));
            ui.painter().hline(
                hdr_rect.x_range(),
                hdr_rect.bottom(),
                Stroke::new(1.0, theme::separator()),
            );

            let mut x = hdr_rect.left();
            header_cell(
                ui,
                Rect::from_min_size(pos2(x, hdr_rect.top()), vec2(name_w, HEADER_H)),
                tr!("Series"),
                SortColumn::Name,
                false,
                view,
            );
            x += name_w;

            header_cell(
                ui,
                Rect::from_min_size(pos2(x, hdr_rect.top()), vec2(LAST_W, HEADER_H)),
                tr!("Last"),
                SortColumn::Last,
                true,
                view,
            );
            x += LAST_W;

            if show_spark {
                let r = Rect::from_min_size(pos2(x, hdr_rect.top()), vec2(SPARK_W, HEADER_H));
                let g = kit::galley(
                    ui,
                    tr!("Trend"),
                    size::CAPTION,
                    MEDIUM,
                    theme::text_secondary(),
                    SPARK_W - 6.0,
                );
                ui.painter().galley(
                    pos2(r.center().x - g.size().x * 0.5, r.center().y - g.size().y * 0.5),
                    g,
                    theme::text_secondary(),
                );
                x += SPARK_W;
            }

            for &h in horizons {
                header_cell(
                    ui,
                    Rect::from_min_size(pos2(x, hdr_rect.top()), vec2(HORIZON_W, HEADER_H)),
                    h.label(),
                    SortColumn::Horizon(h),
                    true,
                    view,
                );
                x += HORIZON_W;
            }

            // Body ScrollArea
            let body_h = ui.available_height().max(80.0);
            egui::ScrollArea::vertical()
                .id_salt("benchmarks-table-vscroll")
                .max_height(body_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_min_width(total_w);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;

                    let mut last_category: Option<&str> = None;
                    for &row in rows {
                        // Category group subheader when sorting by default order (Name asc).
                        if view.sort_col == SortColumn::Name
                            && view.sort_asc
                            && last_category != Some(row.series.category)
                        {
                            last_category = Some(row.series.category);
                            category_band(ui, total_w, row, events);
                        }

                        draw_series_row(
                            ui,
                            total_w,
                            name_w,
                            show_spark,
                            show_actions,
                            horizons,
                            row,
                            view,
                            events,
                        );
                    }
                });
        });
}

fn header_cell(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    col: SortColumn,
    right_align: bool,
    view: &mut BenchmarksView,
) {
    let active = view.sort_col == col;
    let resp = ui
        .interact(
            rect,
            ui.scope_id().with(("bhdr", label)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        if active {
            view.sort_asc = !view.sort_asc;
        } else {
            view.sort_col = col;
            view.sort_asc = matches!(col, SortColumn::Name);
        }
    }
    let text = if active {
        format!("{label}{}", if view.sort_asc { " ↑" } else { " ↓" })
    } else {
        label.to_owned()
    };
    let color = if active || resp.hovered() {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let g = kit::galley(
        ui,
        &text,
        size::CAPTION,
        if active { SEMIBOLD } else { MEDIUM },
        color,
        (rect.width() - 10.0).max(8.0),
    );
    let tx = if right_align {
        rect.right() - 8.0 - g.size().x
    } else {
        rect.left() + 10.0
    };
    ui.painter()
        .galley(pos2(tx, rect.center().y - g.size().y * 0.5), g, color);
}

fn category_band(
    ui: &mut Ui,
    total_w: f32,
    row: &SeriesRow,
    events: &mut Vec<BenchmarksEvent>,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(total_w, 24.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::card_fill(false));
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );
    let title = format!("{}  ·  {}", row.series.industry.short_title(), row.series.category);
    let g = kit::galley(
        ui,
        &title,
        size::CAPTION - 0.5,
        SEMIBOLD,
        theme::text_secondary(),
        (total_w - 50.0).max(80.0),
    );
    ui.painter().galley(
        pos2(rect.left() + 10.0, rect.center().y - g.size().y * 0.5),
        g,
        theme::text_secondary(),
    );

    // Subtle hide-category icon at right of category band.
    let eye_rect = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), vec2(20.0, 20.0));
    let eye = ui
        .interact(
            eye_rect,
            ui.scope_id().with(("hide-cat", row.series.industry.key(), row.series.category)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr!("Hide category"));
    icons::paint(
        ui.painter(),
        Rect::from_center_size(eye_rect.center(), Vec2::splat(11.5)),
        Icon::EyeSlash,
        if eye.hovered() {
            theme::text_primary()
        } else {
            theme::text_tertiary()
        },
    );
    if eye.clicked() {
        events.push(BenchmarksEvent::HideCategory(
            row.series.industry,
            row.series.category,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_series_row(
    ui: &mut Ui,
    total_w: f32,
    name_w: f32,
    show_spark: bool,
    show_actions: bool,
    horizons: &[Horizon],
    row: &SeriesRow,
    view: &mut BenchmarksView,
    events: &mut Vec<BenchmarksEvent>,
) {
    let selected = view.selected_id == row.series.id;
    let overlaid = view.overlays.contains(&row.series.id);
    let (rect, _) = ui.allocate_exact_size(vec2(total_w, ROW_H), Sense::hover());

    // Reserve trailing action rect so clicks on action buttons don't double-trigger row select.
    let row_hit_rect = if show_actions {
        Rect::from_min_max(rect.min, pos2(rect.right() - ACTIONS_W, rect.bottom()))
    } else {
        rect
    };
    let row_id = ui.scope_id().with(("brow", row.series.id));
    let resp = ui
        .interact(row_hit_rect, row_id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);

    let bg = if selected {
        theme::selected_tint(true)
    } else if resp.hovered() {
        theme::ink(12)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 0.0, bg);
    }
    if selected {
        ui.painter().vline(
            rect.left() + 1.5,
            (rect.top() + 4.0)..=(rect.bottom() - 4.0),
            Stroke::new(2.5, theme::text_primary()),
        );
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::ink(14)),
    );

    if resp.clicked() {
        view.selected_id = row.series.id;
    }
    if resp.double_clicked() {
        view.selected_id = row.series.id;
        view.mode = ViewMode::Graph;
    }

    // Right-click context menu via `kit::fitted_context_menu`.
    let view_graph = tr!("View in graph");
    let compare_lbl = if overlaid {
        tr!("Remove from overlay")
    } else {
        tr!("Compare on graph (%)")
    };
    let open_chart = tr!("Open in chart");
    let add_chart = tr!("Add chart");
    let open_tab = tr!("Open in new tab");
    let add_wl = tr!("Add to watchlist");
    let hide_item = tr!("Hide series");
    let hide_cat = tr!("Hide category");
    let mut ctx_rows: Vec<(&str, Option<&str>)> = vec![(view_graph, None)];
    if !selected {
        ctx_rows.push((compare_lbl, None));
    }
    if row.series.chart_symbol.is_some() {
        ctx_rows.push((open_chart, None));
        ctx_rows.push((add_chart, None));
        ctx_rows.push((open_tab, None));
        ctx_rows.push((add_wl, None));
    }
    ctx_rows.push((hide_item, None));
    ctx_rows.push((hide_cat, None));
    kit::fitted_context_menu(ui, &resp, &ctx_rows, |ui| {
        if kit::menu_item(ui, Icon::ChartLine, view_graph, true, false) {
            view.selected_id = row.series.id;
            view.mode = ViewMode::Graph;
            ui.close();
        }
        if !selected
            && kit::menu_item(
                ui,
                Icon::Compare,
                compare_lbl,
                matches!(row.state, RowState::Ready),
                false,
            )
        {
            view.toggle_overlay(row.series.id);
            ui.close();
        }
        if let Some(symbol) = row.series.chart_symbol {
            kit::menu_separator(ui);
            if kit::menu_item(ui, Icon::ChartUptrend, open_chart, true, false) {
                events.push(BenchmarksEvent::OpenChart {
                    symbol,
                    name: row.series.name,
                });
                ui.close();
            }
            if kit::menu_item(ui, Icon::Plus, add_chart, true, false) {
                events.push(BenchmarksEvent::AddChart {
                    symbol,
                    name: row.series.name,
                });
                ui.close();
            }
            if kit::menu_item(ui, Icon::NewWindow, open_tab, true, false) {
                events.push(BenchmarksEvent::OpenInNewTab {
                    symbol,
                    name: row.series.name,
                });
                ui.close();
            }
            if kit::menu_item(ui, Icon::WatchlistAdd, add_wl, true, false) {
                events.push(BenchmarksEvent::AddToWatchlist {
                    symbol,
                    name: row.series.name,
                });
                ui.close();
            }
        }
        kit::menu_separator(ui);
        if kit::menu_item(ui, Icon::EyeSlash, hide_item, true, false) {
            events.push(BenchmarksEvent::HideSeries(row.series.id));
            ui.close();
        }
        if kit::menu_item(ui, Icon::EyeSlash, hide_cat, true, false) {
            events.push(BenchmarksEvent::HideCategory(
                row.series.industry,
                row.series.category,
            ));
            ui.close();
        }
    });

    // Col 1: Name + Short Code + Cadence + Source + Last-Updated date
    let mut x = rect.left();
    let name_r = Rect::from_min_size(pos2(x, rect.top()), vec2(name_w, ROW_H));
    let title_g = kit::galley(
        ui,
        row.series.name,
        size::BODY - 0.5,
        if selected { SEMIBOLD } else { MEDIUM },
        theme::text_primary(),
        (name_w - 18.0).max(60.0),
    );
    ui.painter().galley(
        pos2(name_r.left() + 10.0, name_r.top() + 5.0),
        title_g,
        theme::text_primary(),
    );

    let updated_text = row
        .updated_day
        .map(format_day)
        .unwrap_or_else(|| "—".to_owned());
    let sub = format!(
        "{} · {} · {} · {}",
        row.series.short_code,
        row.series.cadence.label(),
        row.series.source.source_name(),
        updated_text
    );
    let sub_g = kit::galley(
        ui,
        &sub,
        size::CAPTION - 0.5,
        REGULAR,
        theme::text_tertiary(),
        (name_w - 18.0).max(60.0),
    );
    ui.painter().galley(
        pos2(name_r.left() + 10.0, name_r.bottom() - sub_g.size().y - 5.0),
        sub_g,
        theme::text_tertiary(),
    );
    x += name_w;

    // Col 2: Last value + unit OR Key optional / Loading / Error state
    let last_r = Rect::from_min_size(pos2(x, rect.top()), vec2(LAST_W, ROW_H));
    match &row.state {
        RowState::KeyRequired(_) => {
            let badge_r = kit::paint_status_badge(
                ui,
                last_r.right() - 6.0,
                last_r.center().y,
                tr!("Key optional"),
                Tone::Neutral,
            );
            let click_k = ui
                .interact(
                    badge_r,
                    kit::child_button_id(row_id, "key-cfg"),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tr!("Configure key"));
            if click_k.clicked() {
                view.show_keys_drawer = true;
                view.show_hidden_drawer = false;
            }
        }
        RowState::Loading if row.latest.is_none() => {
            let spinner = Rect::from_center_size(last_r.center(), Vec2::splat(14.0));
            kit::loading::LoadingIndicator::new().paint_at(ui, spinner);
        }
        _ => {
            let val_str = row
                .latest
                .map(|v| row.series.format_value(v))
                .unwrap_or_else(|| "—".to_owned());
            let vg = kit::galley(
                ui,
                &val_str,
                size::BODY - 0.5,
                SEMIBOLD,
                theme::text_primary(),
                LAST_W - 10.0,
            );
            ui.painter().galley(
                pos2(last_r.right() - 8.0 - vg.size().x, last_r.top() + 5.0),
                vg,
                theme::text_primary(),
            );
            let ug = kit::galley(
                ui,
                row.series.unit,
                size::CAPTION - 0.5,
                REGULAR,
                theme::text_tertiary(),
                LAST_W - 10.0,
            );
            ui.painter().galley(
                pos2(
                    last_r.right() - 8.0 - ug.size().x,
                    last_r.bottom() - ug.size().y - 5.0,
                ),
                ug,
                theme::text_tertiary(),
            );
        }
    }
    x += LAST_W;

    // Col 3: Inline sparkline
    if show_spark {
        let sp_r = Rect::from_min_size(pos2(x, rect.top()), vec2(SPARK_W, ROW_H)).shrink2(vec2(6.0, 9.0));
        paint_sparkline(ui.painter(), sp_r, &row.sparkline);
        x += SPARK_W;
    }

    // Cols 4..N: Evolution horizons (`7D | 1M | 3M | 6M | 1Y | 3Y | 5Y | 7Y | 10Y | All`)
    for &h in horizons {
        let hr = Rect::from_min_size(pos2(x, rect.top()), vec2(HORIZON_W, ROW_H));
        let pct = row.evolution.get(h);
        let text = format_pct(pct);
        let color = match pct {
            Some(v) if v > 0.05 => theme::up(),
            Some(v) if v < -0.05 => theme::down(),
            Some(_) => theme::text_secondary(),
            None => theme::text_tertiary(),
        };
        let g = kit::galley(
            ui,
            &text,
            size::CAPTION + 0.5,
            if pct.is_some() { MEDIUM } else { REGULAR },
            color,
            HORIZON_W - 8.0,
        );
        ui.painter().galley(
            pos2(hr.right() - 6.0 - g.size().x, hr.center().y - g.size().y * 0.5),
            g,
            color,
        );
        x += HORIZON_W;
    }

    // Trailing compact actions: Compare overlay toggle, Open Chart, Hide
    if show_actions {
        let mut ax = rect.right() - 6.0;
        let cy = rect.center().y;

        // Hide button
        ax -= 20.0;
        let hide_r = Rect::from_center_size(pos2(ax + 10.0, cy), vec2(20.0, 20.0));
        let hide_btn = ui
            .interact(hide_r, kit::child_button_id(row_id, "hide"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tr!("Hide series"));
        icons::paint(
            ui.painter(),
            Rect::from_center_size(hide_r.center(), Vec2::splat(12.0)),
            Icon::EyeSlash,
            if hide_btn.hovered() {
                theme::text_primary()
            } else {
                theme::text_tertiary()
            },
        );
        if hide_btn.clicked() {
            events.push(BenchmarksEvent::HideSeries(row.series.id));
        }

        // Overlay compare toggle
        ax -= 20.0;
        let cmp_r = Rect::from_center_size(pos2(ax + 10.0, cy), vec2(20.0, 20.0));
        let cmp_btn = ui
            .interact(cmp_r, kit::child_button_id(row_id, "cmp"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if overlaid {
                tr!("Remove from overlay")
            } else {
                tr!("Compare on graph (%)")
            });
        if overlaid {
            ui.painter().rect_filled(cmp_r.shrink(2.0), 4.0, theme::selected_tint(true));
        }
        icons::paint(
            ui.painter(),
            Rect::from_center_size(cmp_r.center(), Vec2::splat(12.0)),
            if overlaid { Icon::Check } else { Icon::Compare },
            if overlaid || cmp_btn.hovered() {
                theme::text_primary()
            } else {
                theme::text_tertiary()
            },
        );
        if cmp_btn.clicked() {
            view.toggle_overlay(row.series.id);
        }

        // Open chart button (only for chartable contracts)
        if let Some(symbol) = row.series.chart_symbol {
            ax -= 20.0;
            let ch_r = Rect::from_center_size(pos2(ax + 10.0, cy), vec2(20.0, 20.0));
            let ch_btn = ui
                .interact(ch_r, kit::child_button_id(row_id, "chart"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tr!("Open in chart"));
            icons::paint(
                ui.painter(),
                Rect::from_center_size(ch_r.center(), Vec2::splat(12.0)),
                Icon::ArrowUpRightSquare,
                if ch_btn.hovered() {
                    theme::text_primary()
                } else {
                    theme::text_tertiary()
                },
            );
            if ch_btn.clicked() {
                events.push(BenchmarksEvent::OpenChart {
                    symbol,
                    name: row.series.name,
                });
            }
        }
    }
}

pub(super) fn paint_sparkline(painter: &egui::Painter, rect: Rect, values: &[f64]) {
    if values.len() < 2 || rect.width() < 8.0 || rect.height() < 6.0 {
        return;
    }
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &v in values {
        if v.is_finite() {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    if !min_v.is_finite() || !max_v.is_finite() {
        return;
    }
    let span = (max_v - min_v).abs();
    let first = values[0];
    let last = *values.last().unwrap();
    let color = if last > first + 1e-9 {
        theme::up()
    } else if last < first - 1e-9 {
        theme::down()
    } else {
        theme::text_secondary()
    };

    let n = (values.len() - 1) as f32;
    let pts: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let fx = i as f32 / n;
            let fy = if span < 1e-12 {
                0.5
            } else {
                ((v - min_v) / span) as f32
            };
            pos2(
                rect.left() + fx * rect.width(),
                rect.bottom() - fy * rect.height(),
            )
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.4, color)));
}

pub(super) fn format_day(day: i64) -> String {
    let (y, m, d) = local_charts_market_core::calendar::civil_from_days(day);
    datetime::date(y, m, d)
}
