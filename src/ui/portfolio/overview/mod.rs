//! The portfolio's front page. The balance, history and ranked positions all
//! describe the same projection, in the selected reporting currency.
use crate::i18n::tr_n;
use crate::model::portfolio::gaps::UnpricedAsset;
use crate::model::portfolio::statistics::PortfolioHistoryRange;
use crate::model::portfolio::{PortfolioAsset, PortfolioHolding, PortfolioSnapshot};
use crate::service::discovery::trend::TrendLoader;
use crate::ui::portfolio::charts;
use crate::ui::{kit, theme};
use eframe::egui::{self, Color32, Ui, vec2};
pub(crate) use hero::Balance;
pub(super) mod hero;
mod history;
mod summary;
mod top_holdings;

/// The eight largest positions have their own allocation bars and table rows.
/// "View All" opens the full, searchable list, including the rest.
pub const TOP_COUNT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum OverviewAction {
    Select(String),
    ShowHoldings,
}

pub struct OverviewInput<'a> {
    pub revision: u64,
    pub balance: Balance<'a>,
    pub holdings: &'a [PortfolioHolding],
    /// Intraday for 1D when it is available, daily for every other range.
    pub history: &'a [PortfolioSnapshot],
    pub unpriced: &'a [UnpricedAsset],
    pub net_contributions: f64,
    pub subtitle: &'a dyn Fn(&PortfolioAsset) -> String,
    pub is_loading_history: bool,
    pub now_ms: i64,
    pub utc_offset_secs: i64,
}

pub struct OverviewState {
    pub range: PortfolioHistoryRange,
    selected: Option<String>,
    ranked: top_holdings::Ranked,
    pub(super) trends: TrendLoader,
    target: super::repaint::Destination,
}

impl Default for OverviewState {
    fn default() -> Self {
        #[cfg(not(test))]
        let trends = crate::service::month_trends().clone();
        #[cfg(test)]
        let trends = TrendLoader::new(
            crate::service::discovery::trend::MONTH_DAYS,
            |_, _, _, _| Ok(Vec::new()),
        );
        Self {
            range: Default::default(),
            selected: None,
            ranked: Default::default(),
            trends,
            target: Default::default(),
        }
    }
}

/// The top holdings by value, largest first; unpriced ones last. Equal values keep a fixed
/// order (by market), so rows never swap places between frames.
pub fn top_holdings(holdings: &[PortfolioHolding]) -> Vec<usize> {
    let mut ranked: Vec<usize> = (0..holdings.len()).collect();
    ranked.sort_by(|&i, &j| {
        let (a, b) = (&holdings[i], &holdings[j]);
        b.current_value
            .unwrap_or(0.0)
            .total_cmp(&a.current_value.unwrap_or(0.0))
            .then_with(|| a.asset.key.cmp(&b.asset.key))
    });
    ranked.truncate(TOP_COUNT);
    ranked
}

/// "Portfolio · 3 assets".
pub fn asset_count_text(count: usize) -> String {
    tr_n!(count, "{count} asset", "{count} assets")
}

/// How current the prices behind the total are; colours the dot beside the caption.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PriceStatus {
    /// Every holding has a live price.
    #[default]
    Live,
    /// Some price is a cached one.
    Cached,
    /// Some holding has no price.
    Partial,
    /// None of the open holdings could be priced. A closed portfolio, in
    /// contrast, has a real market value of zero.
    Unpriced,
    /// The valuation failed.
    Unavailable,
}

impl PriceStatus {
    pub(super) fn complete(self) -> bool {
        matches!(self, Self::Live | Self::Cached)
    }
    pub(super) fn has_prices(self) -> bool {
        self.complete() || self == Self::Partial
    }

    fn color(self) -> Color32 {
        match self {
            Self::Live => kit::GREEN,
            Self::Cached | Self::Partial | Self::Unpriced => kit::ORANGE,
            Self::Unavailable => kit::RED,
        }
    }
}

pub fn show_overview(
    ui: &mut Ui,
    state: &mut OverviewState,
    input: &OverviewInput,
) -> Vec<OverviewAction> {
    let mut actions = Vec::new();
    state.ranked.refresh(input);
    egui::ScrollArea::vertical()
        .id_salt("portfolio-overview")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            input.balance.show(ui);
            let width = ui.available_width();
            if width >= 780. {
                let (area, _) = ui.allocate_exact_size(vec2(width, 234.), egui::Sense::hover());
                let split = area.right() - (width * 0.338).clamp(288., 510.);
                let mut left =
                    ui.new_child(egui::UiBuilder::new().max_rect(area.with_max_x(split)));
                history::show(&mut left, state, input);
                ui.painter().vline(
                    split,
                    area.y_range(),
                    egui::Stroke::new(1., theme::separator()),
                );
                let mut right =
                    ui.new_child(egui::UiBuilder::new().max_rect(area.with_min_x(split + 1.)));
                charts::show_allocation(
                    &mut right,
                    &state.ranked.allocation,
                    input.balance.formatter,
                    area.height(),
                );
            } else {
                let (chart, _) = ui.allocate_exact_size(vec2(width, 245.), egui::Sense::hover());
                history::show(
                    &mut ui.new_child(egui::UiBuilder::new().max_rect(chart)),
                    state,
                    input,
                );
                ui.painter().hline(
                    chart.x_range(),
                    chart.bottom(),
                    egui::Stroke::new(1., theme::separator()),
                );
                let rows = input.holdings.len().clamp(3, 9);
                charts::show_allocation(
                    ui,
                    &state.ranked.allocation,
                    input.balance.formatter,
                    58. + rows as f32 * 23.,
                );
            }
            top_holdings::show(ui, state, input, &mut actions);
            summary::performers(ui, input, &mut actions);
        });
    actions
}

#[cfg(test)]
mod tests;
