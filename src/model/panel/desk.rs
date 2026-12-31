//! Curated Trading Desk starting layouts: one-click workspace arrangements combining linked
//! charts and built-in panels (`OptionChain`, `OrderChains`, `Screener`, `News`, Economic
//! Calendar) with full Undo/Redo support.

use crate::i18n::tr;
use local_charts_market_core::DataSource;
use serde::{Deserialize, Serialize};

/// The four curated Trading Desk starting layouts offered in the Grid menu and New tab launcher.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeskPreset {
    /// Primary chart + stacked Option Chain & Order Chains in the right column.
    OptionsDesk,
    /// 2×2 linked charts + right-hand Screener (top) & News (bottom).
    ActiveTrading,
    /// 2×2 futures/macro charts (`ES=F`, `NQ=F`, `CL=F`, `GC=F` when blank) + Economic Calendar.
    FuturesMacro,
    /// 5×2 (10-slot) grid with the right column combined across both rows ready for panel swapping.
    MultiChartFocus,
}

impl DeskPreset {
    pub const ALL: [Self; 4] = [
        Self::OptionsDesk,
        Self::ActiveTrading,
        Self::FuturesMacro,
        Self::MultiChartFocus,
    ];

    pub fn id_salt(self) -> &'static str {
        match self {
            Self::OptionsDesk => "desk-options",
            Self::ActiveTrading => "desk-active-trading",
            Self::FuturesMacro => "desk-futures-macro",
            Self::MultiChartFocus => "desk-multi-chart-focus",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::OptionsDesk => tr!("Options Desk"),
            Self::ActiveTrading => tr!("Active Trading Desk"),
            Self::FuturesMacro => tr!("Futures & Macro Desk"),
            Self::MultiChartFocus => tr!("Multi-Chart Focus"),
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::OptionsDesk => tr!("Chart · Option chain · Order chains"),
            Self::ActiveTrading => tr!("2×2 linked charts · Screener · News"),
            Self::FuturesMacro => tr!("4 macro charts · Economic calendar"),
            Self::MultiChartFocus => tr!("10-slot grid · Combined right panel"),
        }
    }

    /// Starter symbols used only when the tab does not yet have enough charts to populate the desk.
    pub const fn starter_markets(self) -> &'static [(DataSource, &'static str)] {
        match self {
            Self::OptionsDesk => &[(DataSource::Yahoo, "SPY")],
            Self::ActiveTrading => &[
                (DataSource::Yahoo, "SPY"),
                (DataSource::Yahoo, "QQQ"),
                (DataSource::Yahoo, "NVDA"),
                (DataSource::Yahoo, "AAPL"),
            ],
            Self::FuturesMacro => &[
                (DataSource::Yahoo, "ES=F"),
                (DataSource::Yahoo, "NQ=F"),
                (DataSource::Yahoo, "CL=F"),
                (DataSource::Yahoo, "GC=F"),
            ],
            Self::MultiChartFocus => &[
                (DataSource::Yahoo, "SPY"),
                (DataSource::Yahoo, "QQQ"),
                (DataSource::Yahoo, "AAPL"),
                (DataSource::Yahoo, "NVDA"),
                (DataSource::Yahoo, "MSFT"),
                (DataSource::Yahoo, "TSLA"),
                (DataSource::Yahoo, "AMD"),
                (DataSource::Yahoo, "META"),
                (DataSource::Yahoo, "AMZN"),
                (DataSource::Yahoo, "GOOGL"),
            ],
        }
    }
}
