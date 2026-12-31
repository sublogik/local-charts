//! BLS release breakdown drill-down inside the Economic Calendar panel (both docked sidebar and
//! detached window). Flat monochrome layout with width-adaptive columns and 12-month sparklines.

use super::*;
use crate::host::calendar::BlsView;
use egui::{Align2, Color32, Painter, Pos2, Shape, Stroke, pos2};
use local_charts_calendar::bls::{BlsCategory, BlsError, BlsReport, RowMetrics};

/// Draws the BLS breakdown view when `state.breakdown == Some(report)`.
pub(super) fn show(
    ui: &mut Ui,
    state: &mut PanelState,
    input: &Input,
    report: BlsReport,
) -> Option<Action> {
    let mut action = None;
    let bls = input.bls;
    header(ui, state, &mut action, report, bls);
    let cutoff = input.replay.then_some(input.now_ms);
    let period = bls
        .and_then(|view| view.data.as_deref())
        .and_then(|data| data.latest_period(cutoff));
    switcher_and_period(ui, state, input, report, bls, period);
    kit::panel_divider(ui);

    let attribution = tr!("Source: U.S. Bureau of Labor Statistics (public domain)");
    let footer_galley = kit::paragraph(
        ui,
        attribution,
        kit::size::CAPTION,
        kit::REGULAR,
        theme::text_secondary(),
        (ui.available_width() - 2.0 * MARGIN).max(1.0),
    );
    let footer_height = (footer_galley.size().y + 14.0).max(28.0);
    let room = (ui.available_height() - footer_height).max(1.0);

    let mut body = ui.new_child(
        egui::UiBuilder::new().max_rect(
            ui.available_rect_before_wrap()
                .with_max_y(ui.cursor().top() + room),
        ),
    );
    body.set_clip_rect(body.clip_rect().intersect(body.max_rect()));
    show_body(&mut body, input, report, bls, cutoff, &mut action);

    ui.add_space(room);
    footer(ui, footer_height, footer_galley);
    action
}

fn header(
    ui: &mut Ui,
    state: &mut PanelState,
    action: &mut Option<Action>,
    report: BlsReport,
    bls: Option<&BlsView>,
) {
    let width = ui.available_width();
    let loading = bls.is_some_and(|view| view.loading);
    ui.allocate_ui_with_layout(
        vec2(width, TOOLBAR_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(MARGIN - 6.0);
            let back = icons::button(
                ui,
                Icon::ChevronLeft,
                BUTTON,
                theme::text_secondary(),
                tr!("Back to calendar"),
            );
            if back.clicked() {
                state.breakdown = None;
                ui.ctx().request_repaint();
            }
            ui.add_space(4.0);
            let reserved_right = 12.0 + BUTTON * 2.0 + crate::ui::watchlist::frame::controls_width(ui) + 12.0;
            let title_room = (width - (MARGIN - 6.0 + BUTTON + 4.0) - reserved_right).max(1.0);
            let title = kit::galley_fitted(
                ui,
                report_title(report),
                kit::size::TITLE2,
                kit::SEMIBOLD,
                theme::text_primary(),
                title_room,
            );
            let (rect, _) = ui.allocate_exact_size(title.size(), Sense::hover());
            ui.painter().galley(rect.min, title, theme::text_primary());

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                let close = icons::button(
                    ui,
                    Icon::Xmark,
                    BUTTON,
                    theme::text_secondary(),
                    tr!("Close economic calendar"),
                );
                if close.clicked() {
                    *action = Some(Action::Close);
                }
                crate::ui::watchlist::frame::controls(ui);
                if loading {
                    let (slot, _) = ui.allocate_exact_size(Vec2::splat(BUTTON), Sense::hover());
                    kit::loading::LoadingIndicator::new().paint_at(
                        ui,
                        Rect::from_center_size(slot.center(), Vec2::splat(14.0)),
                    );
                } else {
                    let refresh = icons::button(
                        ui,
                        Icon::ResetView,
                        BUTTON,
                        theme::text_secondary(),
                        tr!("Refresh breakdown"),
                    );
                    if refresh.clicked() {
                        *action = Some(Action::RefreshBls(report));
                    }
                }
            });
        },
    );
}

fn switcher_and_period(
    ui: &mut Ui,
    state: &mut PanelState,
    input: &Input,
    report: BlsReport,
    bls: Option<&BlsView>,
    period: Option<(i32, u8)>,
) {
    let width = ui.available_width();
    let inner_width = (width - 2.0 * MARGIN).max(120.0);
    let mut selected = report;
    let options = [
        (BlsReport::Cpi, tr!("CPI")),
        (BlsReport::Employment, tr_c!("economic category", "Jobs")),
        (BlsReport::Ppi, tr!("PPI")),
        (BlsReport::Jolts, tr!("JOLTS")),
    ];
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(MARGIN);
        kit::segmented_filling(
            ui,
            Id::unique(("bls-report-switcher", input.tab)),
            &options,
            &mut selected,
            inner_width,
        );
    });
    if selected != report {
        state.breakdown = Some(selected);
        ui.ctx().request_repaint();
    }

    let (bar, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    let inner = bar.shrink2(vec2(MARGIN, 0.0));
    let left_text = match period {
        Some((year, month)) => {
            let formatted = datetime::month_year(i64::from(year), i64::from(month));
            if input.replay {
                tr!("{period} · Replay", period = formatted)
            } else {
                formatted
            }
        }
        None if input.replay => tr!("Replay mode").to_owned(),
        None => tr!("Monthly U.S. release").to_owned(),
    };
    let status_text = bls.and_then(|view| {
        if view.data.is_some() {
            match view.error {
                Some(BlsError::RateLimited) => Some(tr!("Daily limit reached")),
                Some(_) => Some(tr!("Refresh failed")),
                None => None,
            }
        } else {
            None
        }
    });

    let right_width = if let Some(status) = status_text {
        let g = kit::galley(
            ui,
            status,
            kit::size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
            inner.width() * 0.45,
        );
        let pos = Align2::RIGHT_CENTER
            .align_size_within_rect(g.size(), inner)
            .min;
        let w = g.size().x + 8.0;
        ui.painter().galley(pos, g, theme::text_secondary());
        w
    } else {
        0.0
    };
    let left = kit::galley(
        ui,
        &left_text,
        kit::size::SUBHEADLINE,
        kit::REGULAR,
        theme::text_secondary(),
        (inner.width() - right_width).max(1.0),
    );
    let pos = Align2::LEFT_CENTER
        .align_size_within_rect(left.size(), inner)
        .min;
    ui.painter().galley(pos, left, theme::text_secondary());
}

fn show_body(
    ui: &mut Ui,
    input: &Input,
    report: BlsReport,
    bls: Option<&BlsView>,
    cutoff: Option<i64>,
    action: &mut Option<Action>,
) {
    let area = ui.available_rect_before_wrap();
    let Some(view) = bls else {
        kit::loading::message(ui, area, tr!("Loading BLS breakdown…"));
        return;
    };
    if view.data.is_none() && (view.loading || !view.answered) {
        kit::loading::message(ui, area, tr!("Loading BLS breakdown…"));
        return;
    }
    let Some(breakdown) = view.data.as_deref() else {
        let message = match view.error {
            Some(BlsError::RateLimited) => {
                tr!("BLS public API daily limit reached. Try again later.")
            }
            _ => tr!("Could not load BLS breakdown."),
        };
        egui::Frame::new()
            .inner_margin(egui::Margin::same(MARGIN as i8))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(kit::text(
                        message,
                        kit::size::CALLOUT,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ))
                    .wrap(),
                );
                ui.add_space(10.0);
                if kit::push_button(ui, Some(Icon::ResetView), tr!("Retry"), true).clicked() {
                    *action = Some(Action::RefreshBls(report));
                }
            });
        return;
    };

    let rows = breakdown.rows(cutoff);
    if rows.iter().all(|row| row.latest.is_none()) {
        egui::Frame::new()
            .inner_margin(egui::Margin::same(MARGIN as i8))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(kit::text(
                        tr!("No BLS data available for this replay date."),
                        kit::size::CALLOUT,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ))
                    .wrap(),
                );
            });
        return;
    }

    let columns = Columns::new(ui.available_width());
    columns.heading(ui, report);
    egui::ScrollArea::vertical()
        .id_salt(("bls-breakdown", input.tab, report))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in &rows {
                columns.row(ui, row);
            }
        });
}

fn footer(ui: &mut Ui, height: f32, galley: std::sync::Arc<egui::Galley>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.top(),
        Stroke::new(1.0, theme::separator()),
    );
    let inner = rect.shrink2(vec2(MARGIN, 0.0));
    let pos = pos2(inner.left(), inner.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, theme::text_secondary());
}

struct Columns {
    primary_w: f32,
    yoy_w: f32,
    spark_w: f32,
    spark_gap: f32,
}

impl Columns {
    fn new(available_width: f32) -> Self {
        let inner = (available_width - 2.0 * MARGIN).max(160.0);
        if inner >= 380.0 {
            Self {
                primary_w: 68.0,
                yoy_w: 68.0,
                spark_w: 64.0,
                spark_gap: 10.0,
            }
        } else if inner >= 300.0 {
            Self {
                primary_w: 58.0,
                yoy_w: 58.0,
                spark_w: 50.0,
                spark_gap: 8.0,
            }
        } else {
            Self {
                primary_w: 54.0,
                yoy_w: 54.0,
                spark_w: 42.0,
                spark_gap: 6.0,
            }
        }
    }

    fn spark_rect(&self, inner: Rect) -> Rect {
        Rect::from_min_max(
            pos2(inner.right() - self.spark_w, inner.top()),
            pos2(inner.right(), inner.bottom()),
        )
    }

    fn yoy_rect(&self, inner: Rect) -> Rect {
        let right = inner.right() - self.spark_w - self.spark_gap;
        Rect::from_min_max(
            pos2(right - self.yoy_w, inner.top()),
            pos2(right, inner.bottom()),
        )
    }

    fn primary_rect(&self, inner: Rect) -> Rect {
        let right = inner.right() - self.spark_w - self.spark_gap - self.yoy_w;
        Rect::from_min_max(
            pos2(right - self.primary_w, inner.top()),
            pos2(right, inner.bottom()),
        )
    }

    fn name_width(&self, inner_width: f32) -> f32 {
        (inner_width - self.primary_w - self.yoy_w - self.spark_w - self.spark_gap - 6.0).max(48.0)
    }

    fn heading(&self, ui: &mut Ui, report: BlsReport) {
        let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let inner = outer.shrink2(vec2(MARGIN, 0.0));
        let muted = theme::text_secondary();
        let primary_label = match report {
            BlsReport::Cpi | BlsReport::Ppi => tr!("MoM"),
            BlsReport::Employment | BlsReport::Jolts => tr!("Latest"),
        };
        paint_cell(
            ui,
            inner.with_max_x(inner.left() + self.name_width(inner.width())),
            Align2::LEFT_CENTER,
            tr!("Category"),
            kit::size::SUBHEADLINE,
            muted,
            false,
        );
        paint_cell(
            ui,
            self.primary_rect(inner),
            Align2::RIGHT_CENTER,
            primary_label,
            kit::size::SUBHEADLINE,
            muted,
            false,
        );
        paint_cell(
            ui,
            self.yoy_rect(inner),
            Align2::RIGHT_CENTER,
            tr!("YoY"),
            kit::size::SUBHEADLINE,
            muted,
            false,
        );
        paint_cell(
            ui,
            self.spark_rect(inner),
            Align2::RIGHT_CENTER,
            tr!("12m"),
            kit::size::SUBHEADLINE,
            muted,
            false,
        );
        ui.painter().hline(
            inner.x_range(),
            outer.bottom() - 0.5,
            Stroke::new(1.0, theme::separator()),
        );
    }

    fn row(&self, ui: &mut Ui, row: &RowMetrics) {
        let width = ui.available_width();
        let inner_w = (width - 2.0 * MARGIN).max(160.0);
        let name_w = self.name_width(inner_w);
        let label = category_label(row.spec.category);
        let weight = if row.spec.headline {
            kit::SEMIBOLD
        } else {
            kit::REGULAR
        };
        let ink = theme::text_primary();
        let muted = theme::text_secondary();
        let name_galley = kit::galley_rows(ui, label, kit::size::CALLOUT, weight, ink, name_w, 2);
        let height = (name_galley.size().y + 12.0).max(32.0);
        let (outer, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        if !ui.is_rect_visible(outer) {
            return;
        }
        if row.spec.headline {
            ui.painter()
                .rect_filled(outer, 0.0, theme::quaternary(0.24));
        }
        if response.hovered() {
            ui.painter().rect_filled(outer, 0.0, theme::ink(11));
        }
        let inner = outer.shrink2(vec2(MARGIN, 0.0));
        ui.painter().galley(
            pos2(
                inner.left(),
                inner.center().y - name_galley.size().y / 2.0,
            ),
            name_galley,
            ink,
        );
        let primary = row.primary_text();
        paint_cell(
            ui,
            self.primary_rect(inner),
            Align2::RIGHT_CENTER,
            &primary,
            kit::size::CALLOUT,
            if row.latest.is_some() { ink } else { muted },
            row.spec.headline,
        );
        let yoy = row.yoy_text();
        paint_cell(
            ui,
            self.yoy_rect(inner),
            Align2::RIGHT_CENTER,
            &yoy,
            kit::size::CALLOUT,
            muted,
            false,
        );
        let spark_box = self.spark_rect(inner);
        let spark = Rect::from_center_size(
            spark_box.center(),
            vec2((spark_box.width() - 4.0).max(16.0), 16.0),
        );
        paint_sparkline(ui.painter(), spark, &row.sparkline, row.spec.headline);
        ui.painter().hline(
            inner.x_range(),
            outer.bottom() - 0.5,
            Stroke::new(1.0, theme::ink(19)),
        );

        response.on_hover_ui(|ui| {
            ui.label(kit::text(label, kit::size::CALLOUT, kit::SEMIBOLD, ink));
            let subtitle = match row.latest {
                Some(pt) => format!(
                    "{} · {}",
                    row.spec.series_id,
                    datetime::month_year(i64::from(pt.year), i64::from(pt.month))
                ),
                None => row.spec.series_id.to_owned(),
            };
            ui.weak(subtitle);
            ui.add_space(2.0);
            ui.label(kit::text(
                tr!(
                    "Latest: {latest} · MoM: {mom} · YoY: {yoy}",
                    latest = row.latest_raw_text(),
                    mom = row.mom_text(),
                    yoy = row.yoy_text()
                ),
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                muted,
            ));
        });
    }
}

fn paint_cell(
    ui: &Ui,
    rect: Rect,
    align: Align2,
    text: &str,
    size: f32,
    ink: Color32,
    strong: bool,
) {
    if rect.width() < 1.0 {
        return;
    }
    let weight = if strong { kit::SEMIBOLD } else { kit::REGULAR };
    let galley = if align == Align2::RIGHT_CENTER {
        kit::galley_fitted(ui, text, size, weight, ink, rect.width())
    } else {
        kit::galley(ui, text, size, weight, ink, rect.width())
    };
    let pos = align.align_size_within_rect(galley.size(), rect).min;
    ui.painter().galley(pos, galley, ink);
}

fn paint_sparkline(painter: &Painter, rect: Rect, values: &[f64], emphasis: bool) {
    if values.len() < 2 {
        return;
    }
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for &v in values {
        if v.is_finite() {
            min = min.min(v);
            max = max.max(v);
        }
    }
    if !min.is_finite() || !max.is_finite() {
        return;
    }
    let span = (max - min).abs();
    let (lo, hi) = if span < 1e-9 {
        (min - 1.0, max + 1.0)
    } else {
        (min, max)
    };
    let map_y = |v: f64| -> f32 {
        let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        rect.bottom() - t * rect.height()
    };

    // Subtle zero baseline when the series crosses zero (e.g. negative MoM CPI/Payrolls months).
    if lo < 0.0 && hi > 0.0 {
        let zero_y = map_y(0.0);
        painter.hline(rect.x_range(), zero_y, Stroke::new(1.0, theme::ink(36)));
    }

    let step = rect.width() / (values.len() - 1) as f32;
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| pos2(rect.left() + i as f32 * step, map_y(v)))
        .collect();
    let line_color = if emphasis {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    painter.add(Shape::line(points.clone(), Stroke::new(1.25, line_color)));
    if let Some(&last) = points.last() {
        painter.circle_filled(last, 1.9, line_color);
    }
}

fn report_title(report: BlsReport) -> &'static str {
    match report {
        BlsReport::Cpi => tr!("CPI breakdown"),
        BlsReport::Employment => tr!("Employment breakdown"),
        BlsReport::Ppi => tr!("PPI breakdown"),
        BlsReport::Jolts => tr!("JOLTS breakdown"),
    }
}

fn category_label(category: BlsCategory) -> &'static str {
    match category {
        BlsCategory::CpiAllItems => tr!("All items (headline)"),
        BlsCategory::CpiCore => tr!("Core (ex food & energy)"),
        BlsCategory::CpiShelter => tr!("Shelter"),
        BlsCategory::CpiOer => tr!("Owners' equivalent rent"),
        BlsCategory::CpiRent => tr!("Rent of primary residence"),
        BlsCategory::CpiFood => tr!("Food"),
        BlsCategory::CpiEnergy => tr!("Energy"),
        BlsCategory::CpiServicesExEnergy => tr!("Services (ex energy)"),
        BlsCategory::CpiUsedVehicles => tr!("Used cars & trucks"),
        BlsCategory::CpiNewVehicles => tr!("New vehicles"),
        BlsCategory::CpiMedicalCare => tr!("Medical care"),
        BlsCategory::EmpTotalNonfarm => tr!("Total nonfarm payrolls"),
        BlsCategory::EmpTotalPrivate => tr!("Total private"),
        BlsCategory::EmpManufacturing => tr!("Manufacturing"),
        BlsCategory::EmpHealthCare => tr!("Health care"),
        BlsCategory::EmpLeisureHospitality => tr!("Leisure & hospitality"),
        BlsCategory::EmpGovernment => tr!("Government"),
        BlsCategory::EmpUnemploymentU3 => tr!("Unemployment rate (U-3)"),
        BlsCategory::EmpUnderemploymentU6 => tr!("Underemployment (U-6)"),
        BlsCategory::EmpParticipationRate => tr!("Labor force participation"),
        BlsCategory::EmpAverageHourlyEarnings => tr!("Average hourly earnings"),
        BlsCategory::EmpAverageWeeklyHours => tr!("Average weekly hours"),
        BlsCategory::PpiFinalDemand => tr!("Final demand"),
        BlsCategory::PpiCoreExFoodEnergy => tr!("Core (ex food & energy)"),
        BlsCategory::PpiCoreExFoodEnergyTrade => tr!("Core (ex food, energy & trade)"),
        BlsCategory::PpiGoods => tr!("Final demand goods"),
        BlsCategory::PpiServices => tr!("Final demand services"),
        BlsCategory::PpiTradeServices => tr!("Trade services"),
        BlsCategory::PpiEnergy => tr!("Final demand energy"),
        BlsCategory::JoltsOpenings => tr!("Job openings"),
        BlsCategory::JoltsOpeningsRate => tr!("Job openings rate"),
        BlsCategory::JoltsHires => tr!("Hires"),
        BlsCategory::JoltsQuitsRate => tr!("Quits rate"),
        BlsCategory::JoltsLayoffs => tr!("Layoffs & discharges"),
    }
}
