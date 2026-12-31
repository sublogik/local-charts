use crate::model::indicators::IndicatorConfig;
use crate::model::pine::instance::PineInstance;
use local_charts_chart_core::grid::ColumnSizes;
use local_charts_market_core::market::futures::{CloseBasis, ContinuousAdjustment};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe};
use serde::{Deserialize, Serialize};

/// The per-chart configuration that participates in a layout fingerprint.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ChartConfig {
    pub id: u64,
    pub symbol: String,
    pub source: DataSource,
    /// The chart's own timeframe while the layout's are unlinked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeframe: Option<Timeframe>,
    #[serde(default)]
    pub scale_mode: crate::model::chart::price_scale::PriceScaleMode,
    /// Whether the price scale grows downward: a change is a change to the layout.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scale_inverted: bool,
    /// Changing the lock itself saves the layout. Panning and zooming do not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_bar_ratio: Option<f64>,
    /// The hours the chart shows: a change is a change to the layout.
    #[serde(default, skip_serializing_if = "SessionMode::is_regular")]
    pub session: SessionMode,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dividend_adjusted: bool,
    /// Whether its candles of a day and longer hold the extended hours.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extended_days: bool,
    #[serde(default, skip_serializing_if = "ContinuousAdjustment::is_as_traded")]
    pub continuous_adjustment: ContinuousAdjustment,
    #[serde(default, skip_serializing_if = "CloseBasis::is_last_trade")]
    pub close_basis: CloseBasis,
    #[serde(default)]
    pub appearance: crate::model::ChartAppearance,
    /// Set for a portfolio card; its kind, scope and range are part of the layout.
    #[serde(default)]
    pub card: Option<crate::model::portfolio::card::PortfolioCard>,
    /// The compared markets and how they look: a change is a change to the layout.
    #[serde(
        default,
        skip_serializing_if = "crate::model::overlay::OverlayList::is_empty"
    )]
    pub overlays: crate::model::overlay::OverlayList,
    /// The indicators and scripts on the chart. Every fingerprint a tab takes has them; `None`
    /// only in a base the session stored with a build that did not compare them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studies: Option<ChartStudies>,
}

/// The built-in indicators and Pine scripts on a chart, as a layout's fingerprint compares them.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ChartStudies {
    /// The built-in indicators and which of them are hidden.
    pub indicators: IndicatorConfig,
    /// The scripts in their draw order, without their pane layouts
    /// ([`PineInstance::without_pane_layout`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<PineInstance>,
}

/// A saved script's text and name are the library's, not the layout's: a chart takes them when the
/// script is saved and when it is loaded, and neither is a change to the layout.
impl PartialEq for ChartStudies {
    fn eq(&self, other: &Self) -> bool {
        self.matches(&other.indicators, &other.scripts)
    }
}

impl ChartStudies {
    pub fn new(indicators: IndicatorConfig, scripts: &[PineInstance]) -> Self {
        Self {
            indicators,
            scripts: scripts
                .iter()
                .map(PineInstance::without_pane_layout)
                .collect(),
        }
    }

    /// Compares against live chart studies without cloning or allocating.
    pub fn matches(&self, indicators: &IndicatorConfig, scripts: &[PineInstance]) -> bool {
        self.indicators == *indicators
            && self.scripts.len() == scripts.len()
            && self
                .scripts
                .iter()
                .zip(scripts)
                .all(|(a, b)| a.same_layout_as(b))
    }
}

/// The part of a workspace a saved layout owns, reduced to what decides
/// "has this changed?". Zoom, pane heights and folding, focus, and watchlist edits are excluded;
/// drawings are compared apart, chart by chart.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LayoutSnapshot {
    pub timeframe: Timeframe,
    pub configs: Vec<ChartConfig>,
    pub columns: Vec<Vec<u64>>,
    /// The widths and heights the user dragged; empty for an even grid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<ColumnSizes>,
    /// Linking is part of the layout: changing it is a change to be saved.
    #[serde(default)]
    pub sync: crate::model::ChartSyncSettings,
    /// Panels, stacks and links of slots. Absent in a layout of charts alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panels: Option<crate::model::panel::slot::Arrangement>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_snapshot_round_trips() {
        let snapshot = LayoutSnapshot {
            timeframe: Timeframe::HOUR_1,
            configs: vec![
                ChartConfig {
                    session: Default::default(),
                    dividend_adjusted: false,
                    extended_days: false,
                    continuous_adjustment: ContinuousAdjustment::AsTraded,
                    close_basis: CloseBasis::LastTrade,
                    id: 1,
                    symbol: "BTCUSDT".into(),
                    source: DataSource::Binance,
                    timeframe: None,
                    scale_mode: Default::default(),
                    scale_inverted: false,
                    price_bar_ratio: None,
                    appearance: crate::model::ChartAppearance::default(),
                    card: None,
                    overlays: Default::default(),
                    studies: None,
                },
                ChartConfig {
                    session: Default::default(),
                    dividend_adjusted: false,
                    extended_days: false,
                    continuous_adjustment: ContinuousAdjustment::AsTraded,
                    close_basis: CloseBasis::LastTrade,
                    id: 2,
                    symbol: "ETHUSDT".into(),
                    source: DataSource::Binance,
                    timeframe: None,
                    scale_mode: crate::model::chart::price_scale::PriceScaleMode::Logarithmic,
                    scale_inverted: false,
                    price_bar_ratio: None,
                    appearance: crate::model::ChartAppearance::default(),
                    card: None,
                    overlays: Default::default(),
                    studies: None,
                },
            ],
            columns: vec![vec![1], vec![2]],
            sizes: Vec::new(),
            sync: crate::model::ChartSyncSettings {
                timeframe: true,
                relinked: false,
                crosshair: true,
                horizontal_position: true,
                horizontal_zoom: true,
                symbol: false,
            },
            panels: None,
        };
        let encoded = serde_json::to_string(&snapshot).expect("serialize");
        let decoded: LayoutSnapshot = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn a_chart_type_change_is_a_layout_change_and_a_restyle_is_too() {
        let base = LayoutSnapshot {
            timeframe: Timeframe::HOUR_1,
            configs: vec![ChartConfig {
                session: Default::default(),
                dividend_adjusted: false,
                extended_days: false,
                continuous_adjustment: ContinuousAdjustment::AsTraded,
                close_basis: CloseBasis::LastTrade,
                id: 1,
                symbol: "BTCUSDT".into(),
                source: DataSource::Binance,
                timeframe: None,
                scale_mode: Default::default(),
                scale_inverted: false,
                price_bar_ratio: None,
                appearance: crate::model::ChartAppearance::default(),
                card: None,
                overlays: Default::default(),
                studies: None,
            }],
            columns: vec![vec![1]],
            sizes: Vec::new(),
            sync: Default::default(),
            panels: None,
        };
        let mut other = base.clone();
        assert_eq!(base, other);
        let mut locked = base.clone();
        locked.configs[0].price_bar_ratio = Some(0.0125);
        assert_ne!(base, locked, "an explicit ratio belongs to the layout");
        let mut linked = base.clone();
        linked.sync.horizontal_zoom = false;
        assert_ne!(base, linked, "unlinking charts is a change to the layout");
        other.configs[0].appearance.style.chart_type = crate::model::ChartType::HeikinAshi;
        assert_ne!(
            base, other,
            "the chart type is part of the layout's fingerprint"
        );
        let encoded = serde_json::to_string(&other).unwrap();
        assert_eq!(
            serde_json::from_str::<LayoutSnapshot>(&encoded).unwrap(),
            other
        );
    }
}
