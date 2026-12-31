//! Panels: what a slot of the chart grid, a tab or a window can hold besides a chart.
//!
//! Pure: which kinds there are, how slots hold and stack them ([`slot`]), how layouts that use them
//! are written ([`record`]) and what a hidden one keeps ([`sleep`]). See `docs/panels.md`.

pub mod benchmarks;
pub mod depth;
pub mod desk;
pub mod futures;
pub mod options;
pub mod order_chains;
pub mod record;
pub mod sleep;
pub mod slot;
pub mod tape;
pub mod trading;

use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Quick right-hand placement choice for a grid whose right-hand column has two stacked rows
/// (such as a ten-chart 5×2 grid). Backed by the general [`slot::SlotSpan`] mechanism.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RightSlotSpan {
    /// Replaces only the top-right cell; the bottom-right cell stays visible.
    TopRight,
    /// Combines and spans both right-hand cells (top-right and bottom-right).
    BothRight,
}

/// Every kind of panel the format knows. The names are part of the file format: never rename one.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(from = "String", into = "String")]
pub enum PanelKind {
    Positions,
    Orders,
    Trades,
    Balances,
    OrderTicket,
    OptionChain,
    OrderChains,
    BookTrader,
    Depth,
    TimeAndSales,
    News,
    Futures,
    Performance,
    Watchlist,
    Screener,
    Benchmarks,
    /// A kind a newer version made: kept as it is, and shown as not supported here.
    Unknown(String),
}

impl PanelKind {
    /// The kinds this version can draw, in menu order. The others exist in the format only and are
    /// offered nowhere.
    pub const OFFERED: &[Self] = &[
        Self::Watchlist,
        Self::Screener,
        Self::Performance,
        Self::News,
        Self::OptionChain,
        Self::OrderChains,
        Self::Benchmarks,
        Self::Positions,
        Self::Orders,
        Self::Trades,
        Self::Balances,
        Self::Depth,
        Self::TimeAndSales,
        Self::Futures,
    ];

    pub fn key(&self) -> &str {
        match self {
            Self::Positions => "positions",
            Self::Orders => "orders",
            Self::Trades => "trades",
            Self::Balances => "balances",
            Self::OrderTicket => "order_ticket",
            Self::OptionChain => "option_chain",
            Self::OrderChains => "order_chains",
            Self::BookTrader => "book_trader",
            Self::Depth => "depth",
            Self::TimeAndSales => "time_and_sales",
            Self::News => "news",
            Self::Futures => "futures",
            Self::Performance => "performance",
            Self::Watchlist => "watchlist",
            Self::Screener => "screener",
            Self::Benchmarks => "benchmarks",
            Self::Unknown(key) => key,
        }
    }

    pub fn is_offered(&self) -> bool {
        Self::OFFERED.contains(self)
    }

    /// Whether a link carries a market to and from it. Performance and Balances are about accounts.
    pub fn has_market(&self) -> bool {
        matches!(
            self,
            Self::Watchlist
                | Self::Screener
                | Self::News
                | Self::OptionChain
                | Self::OrderChains
                | Self::Positions
                | Self::Orders
                | Self::Trades
                | Self::Depth
                | Self::TimeAndSales
                | Self::Futures
        )
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Watchlist => tr!("Watchlist"),
            Self::Screener => tr!("Screener"),
            Self::Performance => tr!("Performance"),
            Self::News => tr!("News"),
            Self::OptionChain => tr!("Option chain"),
            Self::OrderChains => tr!("Order chains"),
            Self::Benchmarks => tr!("Benchmarks"),
            Self::Positions => tr!("Positions"),
            Self::Orders => tr!("Orders"),
            Self::Trades => tr!("Trades"),
            Self::Balances => tr!("Balances"),
            Self::Depth => tr!("Market depth"),
            Self::TimeAndSales => tr!("Time & sales"),
            Self::Futures => tr!("Futures"),
            _ => tr!("Unsupported panel"),
        }
    }
}

impl From<String> for PanelKind {
    fn from(key: String) -> Self {
        match key.as_str() {
            "positions" => Self::Positions,
            "orders" => Self::Orders,
            "trades" => Self::Trades,
            "balances" => Self::Balances,
            "order_ticket" => Self::OrderTicket,
            "option_chain" => Self::OptionChain,
            "order_chains" => Self::OrderChains,
            "book_trader" => Self::BookTrader,
            "depth" => Self::Depth,
            "time_and_sales" => Self::TimeAndSales,
            "news" => Self::News,
            "futures" => Self::Futures,
            "performance" => Self::Performance,
            "watchlist" => Self::Watchlist,
            "screener" => Self::Screener,
            "benchmarks" => Self::Benchmarks,
            _ => Self::Unknown(key),
        }
    }
}

impl From<PanelKind> for String {
    fn from(kind: PanelKind) -> Self {
        kind.key().to_owned()
    }
}

/// One panel as it is written. `settings` belong to the kind: a key this version does not know
/// stays in the map, and so does a whole kind.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Panel {
    /// Unique in its tab, among charts and slots too, and never handed out again.
    pub id: u64,
    pub kind: PanelKind,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Panel {
    pub fn new(id: u64, kind: PanelKind) -> Self {
        Self {
            id,
            kind,
            settings: Map::new(),
            rest: Map::new(),
        }
    }

    /// One setting, if it is there and reads as `T`.
    pub fn setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        T::deserialize(self.settings.get(key)?).ok()
    }

    /// Writes one setting. Returns whether that changed it.
    pub fn set(&mut self, key: &str, value: impl Serialize) -> bool {
        let Ok(value) = serde_json::to_value(value) else {
            return false;
        };
        if self.settings.get(key) == Some(&value) {
            return false;
        }
        if value.is_null() {
            return self.settings.remove(key).is_some();
        }
        self.settings.insert(key.to_owned(), value);
        true
    }
}

#[cfg(test)]
mod tests;
