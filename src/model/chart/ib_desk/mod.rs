//! Local US stock chart defaults. Existing charts store independent copies.
use crate::i18n::tr;
use crate::model::chart::appearance::{FACTORY_BEARISH, FACTORY_BULLISH};
use crate::model::chart::canvas::WatermarkMode;
use crate::model::study_templates::Starter;
use crate::model::{ChartAppearance, ChartType, PersistedChart};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandlePreset {
    Classic,
    Gray,
}

impl CandlePreset {
    pub fn for_profile(personal: bool) -> Self {
        if personal { Self::Gray } else { Self::Classic }
    }

    pub fn choices() -> [(Self, &'static str); 2] {
        [
            (Self::Classic, tr!("Green & red")),
            (Self::Gray, tr!("Hollow gray")),
        ]
    }

    /// Change only the candle style and its colors. In particular, switching
    /// looks must leave the user's grid, overlays, studies and price axis alone.
    pub fn apply(self, appearance: &mut ChartAppearance) {
        match self {
            Self::Classic => {
                appearance.bullish = Some(FACTORY_BULLISH);
                appearance.bearish = Some(FACTORY_BEARISH);
                appearance.style.chart_type = ChartType::Candles;
                appearance.style.candles = Default::default();
            }
            Self::Gray => {
                // Fill conveys direction even on a gap reversal, where hollow
                // candles normally take their color from the previous close.
                appearance.bullish = Some([0x78, 0x7b, 0x86]);
                appearance.bearish = appearance.bullish;
                appearance.style.chart_type = ChartType::HollowCandles;
                let edge = Some([0x95, 0x98, 0xa1, 255]);
                appearance.style.hollow = crate::model::chart::kind::CandleSettings {
                    up_border: edge,
                    down_border: edge,
                    ..Default::default()
                };
            }
        }
    }

    pub fn matching(look: &ChartAppearance) -> Option<Self> {
        [Self::Classic, Self::Gray].into_iter().find(|preset| {
            let mut copy = *look;
            preset.apply(&mut copy);
            copy == *look
        })
    }
}

/// Only these exact built-in scripts have a fixed, known relationship
/// between their Pine inputs and the requested history. A matching title,
/// including a renamed copy with an edited expression, is insufficient.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryStudy {
    Daily,
    Weekly,
    Monthly,
    Adr,
}

pub(crate) fn history_study(source: &str) -> Option<HistoryStudy> {
    use HistoryStudy::*;
    use std::sync::LazyLock;
    static AVERAGES: LazyLock<[(String, HistoryStudy); 3]> = LazyLock::new(|| {
        [("D", Daily), ("W", Weekly), ("M", Monthly)].map(|(interval, study)| {
            (
                include_str!("averages.pine").replace("PERIOD", interval),
                study,
            )
        })
    });
    let source = source.trim();
    if !source.starts_with("//@version=6") {
        return None;
    }
    // Existing layouts can cross operating systems. Compare logical lines
    // without allocating a normalized copy each frame.
    let matches = |text: &str| {
        let text = text.trim();
        source == text || source.lines().eq(text.lines())
    };
    if matches(include_str!("adr.pine")) {
        return Some(Adr);
    }
    AVERAGES
        .iter()
        .find_map(|(text, study)| matches(text).then_some(*study))
}

pub const THREE_PANES: [(Timeframe, i64); 3] = [
    (Timeframe::MINUTE_1, 520),
    (Timeframe::MINUTE_15, 275),
    (Timeframe::WEEK_1, 104),
];

pub fn stock_chart(
    id: u64,
    source: DataSource,
    symbol: &str,
    tf: Timeframe,
    count: i64,
    candles: CandlePreset,
) -> PersistedChart {
    let mut saved = chart(id, symbol.into(), tf, count);
    candles.apply(&mut saved.appearance);
    saved.source = source;
    saved.session = source.session_held(&saved.symbol, saved.session);
    saved
}

pub fn appearance() -> ChartAppearance {
    let mut appearance = ChartAppearance::default();
    CandlePreset::Gray.apply(&mut appearance);
    let canvas = &mut appearance.canvas;
    canvas.background.solid = Some([0, 0, 0, 255]);
    canvas.vertical_grid.visible = false;
    canvas.horizontal_grid.visible = false;
    canvas.watermark.mode = WatermarkMode::Hidden;
    canvas.status_line.inputs = false;
    canvas.scale_chart_only = true;
    appearance
}

pub fn chart(id: u64, symbol: String, timeframe: Timeframe, candle_count: i64) -> PersistedChart {
    let studies = Starter::Desk.studies(timeframe);
    PersistedChart {
        id,
        timeframe: Some(timeframe),
        session: SessionMode::Hours24,
        symbol,
        source: DataSource::Ibkr,
        log_scale: false,
        scale_mode: None,
        scale_inverted: false,
        y_zoom: 1.0,
        indicators: studies.native,
        appearance: appearance(),
        drawings: Default::default(),
        pine_instances: studies.scripts,
        candle_count,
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
    }
}
