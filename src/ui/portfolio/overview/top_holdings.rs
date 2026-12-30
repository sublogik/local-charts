//! Ranked positions with the same one-month trails as the watchlist.
use super::{OverviewAction, OverviewInput, OverviewState, hero::text};
use crate::i18n::{tr, tr_c};
use crate::model::portfolio::PortfolioHolding;
use crate::model::portfolio::statistics::{PortfolioStatistics, PortfolioValueChange};
use crate::ui::portfolio::{blocks::tone_or, empty, grid, holdings::chart_symbol, table};
use crate::ui::{accessibility, kit, theme};
use eframe::egui::{self, Align2, Rect, Sense, Ui, pos2, vec2};
use local_charts_market_core::InstrumentId;
use std::sync::Arc;

/// Keep only the displayed slices and indices into this valuation. A day amount uses the
/// model's definition at today's quantity, including its missing-price rule.
#[derive(Default)]
pub(super) struct Ranked {
    for_revision: Option<(u64, u64)>,
    pub(super) allocation: Vec<super::charts::Slice>,
    rows: Vec<(usize, Option<PortfolioValueChange>)>,
}

impl Ranked {
    pub(super) fn refresh(&mut self, input: &OverviewInput) {
        let key = (input.revision, crate::i18n::revision());
        if self.for_revision == Some(key) {
            return;
        }
        self.rows = super::top_holdings(input.holdings)
            .into_iter()
            .map(|i| {
                let holding = &input.holdings[i];
                (
                    i,
                    PortfolioStatistics::new(std::slice::from_ref(holding), &[], &[]).day_change,
                )
            })
            .collect();
        self.allocation = super::charts::slices(input.holdings);
        self.for_revision = Some(key);
    }
}

// The narrow view keeps the name, value and change. All other figures
// remain on the row's tooltip and the full Holdings page.
fn columns(area: Rect) -> [Rect; 8] {
    let inset = if area.width() < 660. { 12. } else { 22. };
    let room = area.shrink2(vec2(inset, 0.));
    let widths = match area.width() {
        w if w >= 950. => [0.176, 0.082, 0.096, 0.11, 0.113, 0.14, 0.135, 0.148],
        w if w >= 730. => [0.25, 0., 0.124, 0.127, 0.127, 0.182, 0., 0.19],
        w if w >= 570. => [0.30, 0., 0.16, 0.145, 0., 0.195, 0., 0.20],
        w if w >= 435. => [0.36, 0., 0., 0.17, 0., 0.23, 0., 0.24],
        _ => [0.38, 0., 0., 0.245, 0., 0.375, 0., 0.],
    };
    let mut x = room.left();
    widths.map(|share| {
        let left = x;
        x += room.width() * share;
        room.with_min_x(if left == room.left() {
            left
        } else {
            (left + 7.).min(x)
        })
        .with_max_x(x)
    })
}

pub(super) fn show(
    ui: &mut Ui,
    state: &mut OverviewState,
    input: &OverviewInput,
    actions: &mut Vec<OverviewAction>,
) {
    let width = ui.available_width();
    let f = input.balance.formatter;
    let (header, _) = ui.allocate_exact_size(vec2(width, 34.), Sense::hover());
    ui.painter().rect_filled(header, 0., theme::surface());
    ui.painter().hline(
        header.x_range(),
        header.top(),
        egui::Stroke::new(1., theme::separator()),
    );
    let titles = [
        tr!("Asset"),
        tr_c!("sparkline column", "1M"),
        tr!("Last"),
        tr!("24h %"),
        tr!("Allocation"),
        tr!("Value"),
        tr!("24h"),
        tr!("Open P&L"),
    ];
    for (i, cell) in columns(header).into_iter().enumerate() {
        let align = match i {
            0 => Align2::LEFT_CENTER,
            1 => Align2::CENTER_CENTER,
            _ => Align2::RIGHT_CENTER,
        };
        text(
            ui,
            cell,
            align,
            titles[i],
            kit::size::SUBHEADLINE,
            kit::REGULAR,
            theme::text_secondary(),
        );
    }
    let rows = &state.ranked.rows;
    if input.balance.loading || rows.is_empty() {
        let (rect, _) = ui.allocate_exact_size(vec2(width, 150.), Sense::hover());
        if input.balance.loading {
            kit::loading::message(ui, rect, tr!("Loading prices…"));
        } else {
            empty::compact(
                ui,
                rect,
                empty::Scene::Holdings,
                tr!("No Open Positions"),
                tr!("Assets you hold appear here."),
            );
        }
        return;
    }
    let current = rows
        .iter()
        .position(|&(i, _)| Some(&input.holdings[i].asset.key) == state.selected.as_ref())
        .unwrap_or(0);
    let trends = state.trends.snapshot();
    let mut wanted = Vec::new();
    for (row, &(index, day)) in rows.iter().enumerate() {
        let h = &input.holdings[index];
        let (area, response) = ui.allocate_exact_size(
            vec2(width, if width >= 950. { 37. } else { 47. }),
            Sense::click(),
        );
        let active = response.hovered() || response.has_focus();
        if active || row == current {
            ui.painter().rect_filled(
                area,
                0.,
                if row == current {
                    theme::selected_tint(active)
                } else {
                    theme::ink(13)
                },
            );
        }
        if row == current {
            ui.painter()
                .rect_filled(area.with_max_x(area.left() + 3.), 0., theme::text_primary());
        }
        let cells = columns(area);
        let ticker = h.asset.display_ticker();
        let name = (input.subtitle)(&h.asset);
        let share = h
            .current_value
            .map_or_else(|| "—".into(), |_| f.percent(h.allocation, 2));
        let amount = h.current_value.map_or_else(|| "—".into(), |v| f.money(v));
        let spoken = tr!(
            "{ticker}: {value} ({share} of portfolio)",
            ticker = ticker,
            value = amount,
            share = share
        );
        let response =
            accessibility::label(response, spoken).on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            state.selected = Some(h.asset.key.clone());
            actions.push(OverviewAction::Select(h.asset.key.clone()));
        }
        if !ui.is_rect_visible(area) {
            continue;
        }
        let primary = theme::text_primary();
        let muted = theme::text_secondary();
        asset_label(ui, cells[0], &ticker, &name, h, width >= 950.);
        if cells[1].width() > 0.
            && !f.privacy
            && let Some(symbol) = chart_symbol(&h.asset)
        {
            let instrument = InstrumentId::new(h.asset.source, symbol);
            let chart = cells[1].shrink2(vec2(4., 8.));
            kit::sparkline::paint(&ui.painter_at(chart), chart, trends.get(&instrument.key()));
            wanted.push(instrument);
        }
        let price = h.current_price.map_or_else(|| "—".into(), |v| f.price(v));
        let pct = h.day_change_percent();
        let change = pct.map_or_else(|| "—".into(), |v| f.signed_percent(v, 2));
        let daily = day.map_or_else(|| "—".into(), |d| f.signed_money(d.amount));
        let open = h
            .unrealized_pnl
            .map_or_else(|| "—".into(), |v| f.signed_money(v));
        let changes = tone_or(f.tone(pct), primary);
        let figures = [
            (2, &price, if h.is_price_stale { muted } else { primary }),
            (3, &change, changes),
            (4, &share, primary),
            (5, &amount, primary),
            (6, &daily, tone_or(f.tone(day.map(|d| d.amount)), primary)),
            (7, &open, tone_or(f.tone(h.unrealized_pnl), primary)),
        ];
        for (col, value, ink) in figures {
            text(
                ui,
                cells[col],
                Align2::RIGHT_CENTER,
                value,
                kit::size::CALLOUT,
                kit::REGULAR,
                ink,
            );
        }
        ui.painter().hline(
            cells[0].left()..=cells[7].right(),
            area.bottom() - 0.5,
            egui::Stroke::new(1., theme::ink(22)),
        );
        response.on_hover_ui(|ui| {
            ui.strong(&ticker);
            ui.weak(&name);
            for (i, value, _) in figures {
                ui.horizontal(|ui| {
                    ui.weak(titles[i]);
                    ui.label(value);
                });
            }
            ui.weak(tr!("Shows this asset's transactions"));
        });
    }
    if !wanted.is_empty() {
        let ctx = ui.ctx().clone();
        state.target.follow(ctx.viewport_id());
        let target = state.target.clone();
        state
            .trends
            .request(&wanted, Arc::new(move || target.repaint(&ctx)));
    }
    ui.allocate_ui_with_layout(
        vec2(width, 35.),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(18.);
            ui.label(kit::text(
                tr!("Top Holdings"),
                kit::size::SUBHEADLINE,
                kit::MEDIUM,
                theme::text_secondary(),
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(18.);
                if grid::link(ui, tr!("View All")) {
                    actions.push(OverviewAction::ShowHoldings);
                }
            });
        },
    );
}

fn asset_label(ui: &Ui, area: Rect, ticker: &str, name: &str, h: &PortfolioHolding, inline: bool) {
    let logo = Rect::from_center_size(
        pos2(area.left() + 11., area.center().y),
        egui::Vec2::splat(22.),
    );
    table::paint_asset_icon(ui, logo, &h.asset);
    let room = area.with_min_x(logo.right() + 9.);
    let title = kit::galley(
        ui,
        ticker,
        kit::size::CALLOUT,
        kit::SEMIBOLD,
        theme::text_primary(),
        room.width(),
    );
    let inline = inline && room.width() > title.size().x + 52.;
    let subtitle = if inline {
        room.with_min_x(room.left() + title.size().x + 13.)
    } else {
        room.with_min_y(room.center().y)
    };
    let name = kit::galley(
        ui,
        name,
        kit::size::SUBHEADLINE,
        kit::REGULAR,
        theme::text_secondary(),
        subtitle.width(),
    );
    let row = if inline {
        room
    } else {
        room.with_max_y(room.center().y)
    };
    ui.painter().galley(
        Align2::LEFT_CENTER
            .align_size_within_rect(title.size(), row)
            .min,
        title,
        theme::text_primary(),
    );
    ui.painter().galley(
        Align2::LEFT_CENTER
            .align_size_within_rect(name.size(), subtitle)
            .min,
        name,
        theme::text_secondary(),
    );
}
