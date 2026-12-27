//! Editable starting points based on public methods, not replicas or endorsements.
//! The source notes in docs/indicator-templates.md identify additions and limitations.
use super::{Studies, library};
use crate::i18n::tr;
use local_charts_market_core::Timeframe;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum Starter {
    Price,
    Desk,
    Momentum,
    Kullamagi,
    Minervini,
    Weinstein,
    Oneil,
    Shannon,
    Raschke,
    Elder,
    Bollinger,
    Wilder,
    Donchian,
}

impl Starter {
    pub const ALL: [Self; 13] = [
        Self::Price,
        Self::Desk,
        Self::Momentum,
        Self::Kullamagi,
        Self::Minervini,
        Self::Weinstein,
        Self::Oneil,
        Self::Shannon,
        Self::Raschke,
        Self::Elder,
        Self::Bollinger,
        Self::Wilder,
        Self::Donchian,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Price => tr!("Price only"),
            Self::Desk => tr!("Multiple timeframes"),
            Self::Momentum => "RSI + MACD",
            Self::Kullamagi => "Kristjan Kullamägi",
            Self::Minervini => "Mark Minervini",
            Self::Weinstein => "Stan Weinstein",
            Self::Oneil => "William O’Neil",
            Self::Shannon => "Brian Shannon",
            Self::Raschke => "Linda Bradford Raschke",
            Self::Elder => "Alexander Elder",
            Self::Bollinger => "John Bollinger",
            Self::Wilder => "J. Welles Wilder",
            Self::Donchian => "Richard Donchian",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Price => tr!("Start with candles. Add studies whenever you want."),
            Self::Desk => tr!(
                "Daily, weekly and monthly averages keep their own periods as you zoom. The profile follows the visible bars."
            ),
            Self::Momentum => {
                tr!("Compare momentum with the gap between two exponential averages.")
            }
            Self::Kullamagi => tr!(
                "Watch how price consolidates around the 10, 20 and 50-day averages. ADR measures the typical daily range."
            ),
            Self::Minervini => tr!(
                "Compare the 50, 150 and 200-day averages with the 52-week range. This covers the price portion of the Trend Template."
            ),
            Self::Weinstein => tr!(
                "On a weekly chart, compare the slope of the 30-week average with price and volume."
            ),
            Self::Oneil => tr!(
                "Use a daily chart to compare price with the 50 and 200-day averages and volume with its 50-day average."
            ),
            Self::Shannon => tr!(
                "Compare session VWAP with a daily anchored VWAP. Start at the new year or choose a date in Inputs."
            ),
            Self::Raschke => tr!(
                "The oscillator subtracts the 10-bar SMA from the 3-bar SMA. Its signal line averages that difference over 16 bars."
            ),
            Self::Elder => tr!(
                "Candles turn green when the 13-bar EMA and MACD histogram both rise, red when both fall and blue otherwise."
            ),
            Self::Bollinger => tr!(
                "Bands sit two standard deviations above and below a 20-bar average. %b locates the close between them."
            ),
            Self::Wilder => {
                tr!("Compare momentum, range and trend strength with 14-period RSI, ATR and ADX.")
            }
            Self::Donchian => tr!(
                "The channel marks the previous 20 bars’ high and low. The current bar is excluded."
            ),
        }
    }

    pub fn reference(self) -> Option<&'static str> {
        match self {
            Self::Kullamagi => Some(
                "https://qullamaggie.com/my-3-timeless-setups-that-have-made-me-tens-of-millions/",
            ),
            Self::Minervini => Some(
                "https://www.incrediblecharts.com/stock_screener/stock_screener-minervini-trend-template.php",
            ),
            Self::Weinstein => Some("https://www.ebc.com/forex/stan-weinstein-stage-analysis"),
            Self::Oneil => Some(
                "https://get.investors.com/wp-content/uploads/2023/05/MS-How-to-Read-Stock-Charts.pdf",
            ),
            Self::Shannon => Some(
                "https://cmtassociation.org/wp-content/uploads/2024/01/Shannon-Specific-Anchored-VWAP-Strategies-1.pdf#page=24",
            ),
            Self::Raschke => Some(
                "https://lindaraschke.net/wp-content/uploads/2013/12/raschke_pt2_0304.pdf#page=3",
            ),
            Self::Elder => Some(
                "https://chartschool.stockcharts.com/table-of-contents/chart-analysis/chart-types/elder-impulse-system",
            ),
            Self::Bollinger => Some("https://www.bollingerbands.com/bollinger-band-rules"),
            Self::Wilder => Some(
                "https://chartschool.stockcharts.com/table-of-contents/technical-indicators-and-overlays/technical-indicators/relative-strength-index-rsi",
            ),
            Self::Donchian => Some(
                "https://chartschool.stockcharts.com/table-of-contents/technical-indicators-and-overlays/technical-overlays/price-channels",
            ),
            _ => None,
        }
    }

    fn items(self) -> &'static [&'static str] {
        match self {
            Self::Price => &[],
            Self::Desk => &[
                "volume", "session", "ema3", "daily", "weekly", "monthly", "adr",
            ],
            Self::Momentum => &["rsi", "macd"],
            Self::Kullamagi => &["swing", "volume", "adr"],
            Self::Minervini => &["trend", "range", "volume"],
            Self::Weinstein => &["stage", "volume"],
            Self::Oneil => &["growth", "volume-ma"],
            Self::Shannon => &["avwap", "session", "volume"],
            Self::Raschke => &["lbr", "volume"],
            Self::Elder => &["impulse", "macd"],
            Self::Bollinger => &["bands", "percent-b"],
            Self::Wilder => &["rsi", "atr", "adx-dmi"],
            Self::Donchian => &["channel", "volume"],
        }
    }

    pub fn studies(self, tf: Timeframe) -> Studies {
        let mut set = Studies::default();
        if self == Self::Price {
            return set;
        }
        set.native.visible_volume_profile = self == Self::Desk;
        let items = library();
        for &code in self.items() {
            if self == Self::Desk && code == "adr" && tf.is_intraday() {
                continue;
            }
            if self == Self::Shannon && code == "session" && !tf.is_intraday() {
                continue;
            }
            let mut script = items
                .iter()
                .find(|i| i.code == code)
                .expect("bundled template study")
                .instance();
            if code == "adr" {
                script.pane.share = Some(0.15);
            }
            set.add(script);
        }
        set
    }
}
