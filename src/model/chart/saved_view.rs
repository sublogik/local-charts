//! A named, saved chart layout — the "Saved View" feature. One row per layout under the
//! `saved_view` document table, restored into a workspace by the layout controller.
//!
//! Mirrors the Swift `SavedView`, with `Decimal`→`f64`/`UUID`→`u64`/`Date`→epoch-ms. Swift's
//! `tickers` + `tickerConfigs` collapse into one `charts` list (each chart carries its symbol).

use crate::model::PersistedChart;
use crate::model::panel::{PanelKind, slot::Content};
use crate::model::portfolio::card::CardKind;
use local_charts_chart_core::grid::{self, ChartColumn};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedView {
    pub id: u64,
    pub name: String,
    pub timeframe: Timeframe,
    pub created_at_ms: i64,
    /// Per-chart configs, in grid order.
    pub charts: Vec<PersistedChart>,
    /// Column membership and order. `None` means the default two-column layout.
    #[serde(default)]
    pub columns: Option<Vec<ChartColumn>>,
    /// The scroll-zoom candle count at save time.
    #[serde(default)]
    pub candle_count: i64,
    /// When this layout was last opened or saved. `None` keeps it out of "Recently used".
    #[serde(default)]
    pub last_opened_at_ms: Option<i64>,
    /// Whether edits write back without asking. `None` = off.
    #[serde(default)]
    pub autosave: Option<bool>,
    /// Which parts of horizontal navigation the charts share. Older rows have none and open linked, the default.
    #[serde(default)]
    pub sync: crate::model::ChartSyncSettings,
    /// The slots of a layout that is kept with those with panels (`model::panel::record`), even one
    /// that has none left. Never written here: a chart layout's row stays as every version knows it.
    #[serde(skip)]
    pub panels: Option<crate::model::panel::slot::Arrangement>,
}

/// Just the library entry and its resolved grid. The index never needs to retain a
/// layout's drawings, scripts or indicator settings to show its thumbnail.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutPreview {
    pub id: u64,
    pub name: String,
    pub linked: bool,
    pub panes: std::sync::Arc<[LayoutPane]>,
}

#[derive(Debug, PartialEq)]
pub struct LayoutPane {
    /// Fractions of the full grid, shared by the small and large previews.
    pub x: (f32, f32),
    pub y: (f32, f32),
    content: PreviewContent,
}

/// Never retain panel settings, portfolio amounts or the contents of hidden tabs.
#[derive(Debug, PartialEq)]
enum PreviewContent {
    Panel(PanelKind),
    Card(CardKind),
    Market(PreviewMarket),
}

impl LayoutPane {
    pub fn market(&self) -> Option<&PreviewMarket> {
        match &self.content {
            PreviewContent::Market(market) => Some(market),
            PreviewContent::Panel(_) | PreviewContent::Card(_) => None,
        }
    }

    pub fn panel(&self) -> Option<&PanelKind> {
        match &self.content {
            PreviewContent::Panel(kind) => Some(kind),
            PreviewContent::Card(_) | PreviewContent::Market(_) => None,
        }
    }

    pub fn title(&self) -> String {
        match &self.content {
            PreviewContent::Panel(kind) => kind.title().to_owned(),
            PreviewContent::Card(kind) => kind.display_title().to_owned(),
            PreviewContent::Market(chart) => chart
                .title
                .clone()
                .unwrap_or_else(|| chart.source.display_symbol(&chart.symbol)),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct PreviewMarket {
    pub source: DataSource,
    pub symbol: String,
    pub title: Option<String>,
    pub timeframe: Timeframe,
    pub session: SessionMode,
    pub extended_days: bool,
    pub dividend_adjusted: bool,
    pub continuous_adjustment: local_charts_market_core::ContinuousAdjustment,
    pub close_basis: local_charts_market_core::CloseBasis,
    pub multi_series: bool,
}

impl SavedView {
    pub fn preview(&self) -> LayoutPreview {
        // Resolve even legacy or incomplete columns exactly as opening the layout does.
        let ids: Vec<_> = self.charts.iter().map(|chart| chart.id).collect();
        let mut slots = self.panels.clone().unwrap_or_default();
        let places = slots.repair(&ids);
        let mut next_id = ids
            .iter()
            .copied()
            .chain(slots.ids())
            .max()
            .unwrap_or_default()
            .saturating_add(1);
        let mut columns = grid::resolved(self.columns.as_deref(), &places, &mut next_id);
        slots.settle(&mut columns);
        let widths = grid::spans(1.0, &grid::column_shares(&columns));
        let mut panes = Vec::with_capacity(places.len());
        for (column, across) in columns.iter().zip(widths) {
            let heights = grid::spans(1.0, &column.row_shares());
            for (&id, down) in column.chart_ids().iter().zip(heights) {
                let (x, y) = if column.horizontal() {
                    (down, across)
                } else {
                    (across, down)
                };
                let content = match slots.shown_at(id) {
                    Content::Panel(panel) => PreviewContent::Panel(panel.kind),
                    Content::Chart(chart_id) => {
                        let Some(chart) = self.charts.iter().find(|chart| chart.id == chart_id)
                        else {
                            continue;
                        };
                        if let Some(card) = chart.card {
                            PreviewContent::Card(card.kind)
                        } else {
                            PreviewContent::Market(PreviewMarket {
                                source: chart.source,
                                symbol: chart.symbol.clone(),
                                title: chart.title.clone(),
                                timeframe: chart.timeframe.unwrap_or(self.timeframe),
                                session: chart.session,
                                extended_days: chart.extended_days,
                                dividend_adjusted: chart.dividend_adjusted,
                                continuous_adjustment: chart.continuous_adjustment,
                                close_basis: chart.close_basis,
                                multi_series: !chart.pm_series.is_empty(),
                            })
                        }
                    }
                };
                panes.push(LayoutPane { x, y, content });
            }
        }
        LayoutPreview {
            id: self.id,
            name: self.name.clone(),
            linked: self.sync.symbol,
            panes: panes.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::IndicatorConfig;
    use local_charts_market_core::DataSource;

    fn view() -> SavedView {
        SavedView {
            id: 1,
            name: "BTC watch".into(),
            timeframe: Timeframe::HOUR_1,
            created_at_ms: 1_000,
            charts: vec![PersistedChart {
                session: Default::default(),
                timeframe: None,
                id: 1,
                symbol: "BTCUSDT".into(),
                source: DataSource::Binance,
                log_scale: false,
                scale_mode: None,
                scale_inverted: false,
                y_zoom: 1.0,
                indicators: IndicatorConfig::default(),
                appearance: crate::model::ChartAppearance::default(),
                drawings: Default::default(),
                pine_instances: Vec::new(),
                candle_count: 200,
                viewport: Default::default(),
                title: None,
                pm_series: Vec::new(),
                image_url: None,
                card: None,
                overlays: Default::default(),
                legend_collapsed: false,
                dividend_adjusted: false,
                extended_days: false,
                continuous_adjustment: Default::default(),
                close_basis: Default::default(),
            }],
            columns: Some(vec![ChartColumn::new(1, vec![1])]),
            candle_count: 200,
            last_opened_at_ms: Some(2_000),
            autosave: Some(true),
            sync: crate::model::ChartSyncSettings {
                timeframe: true,
                relinked: false,
                crosshair: true,
                horizontal_position: true,
                horizontal_zoom: false,
                symbol: false,
            },
            panels: None,
        }
    }

    #[test]
    fn round_trips() {
        let encoded = serde_json::to_string(&view()).expect("serialize");
        let decoded: SavedView = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, view());
    }

    #[test]
    fn old_rows_without_optional_fields_decode() {
        let json = r#"{"id":1,"name":"BTC","timeframe":"Hour","created_at_ms":1000,"charts":[]}"#;
        let decoded: SavedView = serde_json::from_str(json).expect("deserialize");
        assert_eq!(decoded.columns, None);
        assert_eq!(decoded.candle_count, 0);
        assert_eq!(decoded.last_opened_at_ms, None);
        assert_eq!(decoded.autosave, None);
    }
}
