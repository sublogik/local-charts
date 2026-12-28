//! What a picture says above a chart: the words of its header, without its buttons. A picture has
//! no header of its own, and one of several charts would not say which is which.

use super::legend_change::BarChange;
use super::{ChartCard, SnapshotInput};
use crate::model::ChartType;
use crate::model::chart::price_format::PriceFormat;
use eframe::egui::Color32;
use local_charts_market_core::DataSource;

/// The words of a chart's header, each list longest first: the one that fits is drawn.
pub struct SnapshotTitle {
    pub names: Vec<String>,
    pub contexts: Vec<String>,
    /// The last bar's change and its colour.
    pub changes: Vec<(String, Color32)>,
    pub delay: Option<std::time::Duration>,
}

impl ChartCard {
    /// What the header says of the chart `input` pictures; `None` where it is set to say nothing.
    pub fn snapshot_title(&self, input: &SnapshotInput) -> Option<SnapshotTitle> {
        let (symbol, source) = (input.symbol, input.source);
        let status = self.appearance.canvas.status_line;
        if !status.symbol_title {
            return None;
        }
        let mut names = vec![self.header_name(symbol, source)];
        if !source.is_opaque(symbol) && !source.is_prediction_market() {
            names.push(source.display_symbol(symbol));
        }
        let change = status.bar_change.then_some(()).and_then(|()| {
            let [.., before, last] = input.candles else {
                return None;
            };
            // The bar's own colour, as the header has it; where no bar is drawn, the change's.
            let chart_type = self.plotted_type(source);
            let from = match chart_type {
                ChartType::Line
                | ChartType::LineWithMarkers
                | ChartType::StepLine
                | ChartType::Area
                | ChartType::HlcArea
                | ChartType::Baseline => before.close,
                _ if source.is_line_chart() => before.close,
                _ => last.open,
            };
            let color = self.bar_colors(chart_type).segment(from, last.close);
            BarChange::new(last, Some(before.close), color)
        });
        let changes = change.map_or_else(Vec::new, |change| {
            let pinned = self.appearance.price_format();
            let priced = !source.is_prediction_market() && source != DataSource::CoinMarketCap;
            let amount = priced.then(|| {
                change.text(Some(PriceFormat {
                    decimals: pinned.decimals.or(source.quoted_decimals(symbol)),
                    in_units: source.quoted_in_units(symbol),
                    ..pinned
                }))
            });
            amount
                .into_iter()
                .chain([change.text(None)])
                .map(|text| (text, change.color))
                .collect()
        });
        Some(SnapshotTitle {
            names,
            contexts: self.header_contexts(symbol, source),
            changes,
            delay: self.shown_delay(symbol, source),
        })
    }
}
