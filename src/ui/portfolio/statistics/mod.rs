//! The Portfolio's Statistics tab: performance, value range, activity and P&L by asset. A pure
//! view over the statistics the host computes.

use crate::i18n::{tr, tr_n};
use crate::model::portfolio::format::PortfolioValueFormatter;
use crate::model::portfolio::gaps::UnpricedAsset;
use crate::model::portfolio::statistics::{PnlBar, PortfolioStatistics};
use crate::ui::icons::Icon;
use crate::ui::kit::time_text::date_text;
use crate::ui::portfolio::blocks::{
    CARD_HEIGHT, SIDE_WIDTH, StatCard, WIDE_MIN, grid, panel_height, split,
};
use eframe::egui::{self, Ui};
use hero::statistics_hero;
use pnl::pnl_panel;
use range::range_strip;
use win_rate::win_panel;

mod hero;
mod pnl;
mod range;
mod win_rate;

pub struct StatisticsInput<'a> {
    pub stats: &'a PortfolioStatistics,
    pub status: crate::ui::portfolio::overview::PriceStatus,
    pub caption: &'a str,
    pub bars: &'a (Vec<PnlBar>, f64),
    pub unpriced: &'a [UnpricedAsset],
    pub formatter: PortfolioValueFormatter,
    pub now_ms: i64,
    pub utc_offset_secs: i64,
}

/// "3 buys · 1 sell".
pub fn activity_caption(buys: usize, sells: usize) -> String {
    format!(
        "{} · {}",
        tr_n!(buys, "{count} buy", "{count} buys"),
        tr_n!(sells, "{count} sell", "{count} sells")
    )
}

/// "Tracking since Jan 15, 2024" caption: how long ago, in words.
pub fn tracking_caption(since_ms: i64, now_ms: i64) -> String {
    let days = ((now_ms - since_ms) / 86_400_000).max(0);
    match days {
        0 => tr!("today").to_owned(),
        1..=59 => tr_n!(days, "{count} day ago", "{count} days ago"),
        60..=729 => tr_n!(days / 30, "{count} month ago", "{count} months ago"),
        _ => tr_n!(days / 365, "{count} year ago", "{count} years ago"),
    }
}

/// The Win Rate panel's content height at least: beside the P&L panel it grows so the side column
/// (the panel over the activity cards) ends level with the bars.
const WIN_CONTENT: f32 = 156.0;
const RANGE_HEIGHT: f32 = 96.0;
/// The P&L rows share their panel's height, kept within these.
const PNL_ROW_MIN: f32 = 37.;
const PNL_ROW_MAX: f32 = 54.0;
/// Below this row width the P&L percentage is dropped, so the bars keep some room.
const PNL_COMPACT: f32 = 520.0;

pub fn show_statistics(ui: &mut egui::Ui, input: &StatisticsInput) {
    let f = input.formatter;
    let stats = input.stats;
    egui::ScrollArea::vertical()
        .id_salt("portfolio-statistics")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let width = ui.available_width();
            statistics_hero(ui, input);
            value_cards(ui, input, stats);
            range_strip(ui, input, stats);
            let rows_height = stats.asset_results.len().max(1) as f32 * PNL_ROW_MIN;
            let results =
                |ui: &mut Ui, height| pnl_panel(ui, &stats.asset_results, input.bars, f, height);
            if width >= WIDE_MIN {
                let cards = 2. * CARD_HEIGHT;
                let total = panel_height(rows_height).max(panel_height(WIN_CONTENT) + cards);
                split(
                    ui,
                    [width - SIDE_WIDTH, SIDE_WIDTH],
                    0.,
                    &mut (),
                    |ui, _| {
                        results(ui, total - panel_height(0.));
                    },
                    |ui, _| {
                        // Don't push activity off screen in a very large portfolio.
                        let win = (total - cards - panel_height(0.)).min(232.);
                        win_panel(ui, stats, win);
                        activity_cards(ui, input, stats);
                    },
                );
            } else {
                win_panel(ui, stats, WIN_CONTENT);
                results(ui, rows_height.max(WIN_CONTENT));
                activity_cards(ui, input, stats);
            }
        });
}

fn value_cards(ui: &mut Ui, input: &StatisticsInput, stats: &PortfolioStatistics) {
    let f = input.formatter;
    let on = |ms: i64| date_text(ms + input.utc_offset_secs * 1_000);
    grid(
        ui,
        &[
            StatCard::new(
                tr!("Current Value"),
                if input.status.has_prices() {
                    f.money(stats.total_value)
                } else {
                    "—".to_owned()
                },
            )
            .icon(Icon::Briefcase),
            StatCard::new(tr!("Cost Basis"), f.money(stats.cost_basis)).icon(Icon::Banknote),
            StatCard::new(
                tr!("Portfolio High"),
                stats.high.map_or("—".to_owned(), |e| f.money(e.value)),
            )
            .caption(stats.high.map(|e| on(e.timestamp)))
            .placeholder(stats.high.is_none())
            .icon(Icon::ArrowUp),
            StatCard::new(
                tr!("Portfolio Low"),
                stats.low.map_or("—".to_owned(), |e| f.money(e.value)),
            )
            .caption(stats.low.map(|e| on(e.timestamp)))
            .placeholder(stats.low.is_none())
            .icon(Icon::ArrowDown),
        ],
    );
}

fn activity_cards(ui: &mut Ui, input: &StatisticsInput, stats: &PortfolioStatistics) {
    let f = input.formatter;
    let on = |ms: i64| date_text(ms + input.utc_offset_secs * 1_000);
    grid(
        ui,
        &[
            StatCard::new(tr!("Transactions"), stats.transaction_count.to_string())
                .caption(Some(activity_caption(stats.buy_count, stats.sell_count)))
                .icon(Icon::Exchange),
            StatCard::new(tr!("Assets"), stats.asset_count.to_string())
                .caption(Some(tr!(
                    "{winners} in profit · {losers} at a loss",
                    winners = stats.winners,
                    losers = stats.losers
                )))
                .icon(Icon::Layers),
            StatCard::new(tr!("Fees Paid"), f.money(stats.fees_paid)).icon(Icon::Percent),
            StatCard::new(
                tr!("Tracking Since"),
                stats.first_transaction.map_or("—".to_owned(), on),
            )
            .caption(
                stats
                    .first_transaction
                    .map(|t| tracking_caption(t, input.now_ms)),
            )
            .placeholder(stats.first_transaction.is_none())
            .icon(Icon::List),
        ],
    );
}

#[cfg(test)]
mod tests;
