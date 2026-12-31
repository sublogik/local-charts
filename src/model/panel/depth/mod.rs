//! Pure domain model for the Market Depth (Order Book / Level 2 DOM) grid panel
//! (`PanelKind::Depth`).
//!
//! Computes mid price, bid/ask spread (absolute & bps), order-book imbalance %, cumulative
//! depth curves, and persisted user preferences purely from [`Ladder`] snapshots with full
//! NaN/Inf safety and zero I/O or UI dependencies.

#[cfg(test)]
mod tests;

use local_charts_market_core::depth::{DepthMarket, Ladder, Price, market_of};
use local_charts_market_core::{DataSource, InstrumentId};
use serde::{Deserialize, Serialize};

/// Persisted `Panel.settings` key for `PanelKind::Depth`.
pub const DEPTH_SETTINGS_KEY: &str = "depth";

/// User preferences persisted in `Panel.settings`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DepthSettings {
    /// Selected tick-group step in `Price::units()`; `None` uses the automatic market grouping.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_units: Option<i128>,
    /// When `true`, the panel freezes its displayed book and drops live stream demand.
    pub paused: bool,
    /// Whether the collapsible cumulative depth mini-chart is shown (auto-hidden on compact slots).
    pub show_chart: bool,
}

impl Default for DepthSettings {
    fn default() -> Self {
        Self {
            group_units: None,
            paused: false,
            show_chart: true,
        }
    }
}

impl DepthSettings {
    pub fn group_price(&self) -> Option<Price> {
        self.group_units
            .filter(|&u| u > 0)
            .map(Price::from_units)
    }

    pub fn set_group_price(&mut self, group: Option<Price>) {
        self.group_units = group.filter(|p| *p > Price::ZERO).map(Price::units);
    }
}

/// Whether the active Link Group instrument has a supported live Level 2 order-book feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DepthFeedTarget {
    /// Supported exchange depth feed (`Binance`, `Bybit`, `Bitvavo`).
    Supported(DepthMarket),
    /// Active symbol's venue does not publish a Level 2 depth socket (e.g., Yahoo equities).
    Unsupported {
        source: DataSource,
        symbol: String,
    },
    /// No active market in the Link Group (or panel unlinked with no focus).
    NoMarket,
}

impl DepthFeedTarget {
    pub fn resolve(market: Option<&InstrumentId>) -> Self {
        let Some(instrument) = market else {
            return Self::NoMarket;
        };
        if let Some(depth) = market_of(instrument.source, &instrument.symbol) {
            Self::Supported(depth)
        } else {
            Self::Unsupported {
                source: instrument.source,
                symbol: instrument.symbol.clone(),
            }
        }
    }
}

/// Summary statistics computed from the visible [`Ladder`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthMetrics {
    pub best_bid: Option<Price>,
    pub best_ask: Option<Price>,
    pub mid_price: Option<f64>,
    pub spread: Option<f64>,
    pub spread_bps: Option<f64>,
    pub total_bid_size: f64,
    pub total_ask_size: f64,
    pub bid_imbalance_pct: f64,
    pub ask_imbalance_pct: f64,
    pub has_liquidity: bool,
}

impl Default for DepthMetrics {
    fn default() -> Self {
        Self {
            best_bid: None,
            best_ask: None,
            mid_price: None,
            spread: None,
            spread_bps: None,
            total_bid_size: 0.0,
            total_ask_size: 0.0,
            bid_imbalance_pct: 50.0,
            ask_imbalance_pct: 50.0,
            has_liquidity: false,
        }
    }
}

/// One cumulative side level (ordered from best price outward) for split L2 and depth-curve views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthCurvePoint {
    pub price: Price,
    pub size: f64,
    pub cumulative: f64,
    pub notional: f64,
    pub cumulative_notional: f64,
    /// `0.0..=1.0` relative to the deepest cumulative level across both sides.
    pub fill_ratio: f64,
}

/// Full cumulative breakdown derived from a [`Ladder`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DepthBreakdown {
    pub metrics: DepthMetrics,
    /// Cumulative size at each index of `ladder.rows` (bids accumulate downward from best bid,
    /// asks accumulate upward from best ask).
    pub row_cum_bid: Vec<f64>,
    pub row_cum_ask: Vec<f64>,
    pub max_row_cum: f64,
    /// Bid levels ordered best (highest) to farthest (lowest).
    pub bids: Vec<DepthCurvePoint>,
    /// Ask levels ordered best (lowest) to farthest (highest).
    pub asks: Vec<DepthCurvePoint>,
}

fn finite_pos(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

/// Computes imbalance %, mid/spread/bps, per-row cumulative sizes, and bid/ask cumulative curves
/// from a [`Ladder`]. Strictly safe against NaN, Infinity, crossed books, and empty ladders.
pub fn analyze_ladder(ladder: &Ladder) -> DepthBreakdown {
    let best_bid = ladder.best_bid;
    let best_ask = ladder.best_ask;

    let (mid_price, spread, spread_bps) = match (best_bid, best_ask) {
        (Some(b), Some(a)) => {
            let bf = b.as_f64();
            let af = a.as_f64();
            if bf.is_finite() && af.is_finite() {
                let mid = (bf + af) * 0.5;
                let spr = af - bf;
                let bps = if mid > 0.0 && spr.is_finite() {
                    let raw = (spr / mid) * 10_000.0;
                    raw.is_finite().then_some(raw)
                } else {
                    None
                };
                (mid.is_finite().then_some(mid), spr.is_finite().then_some(spr), bps)
            } else {
                (None, None, None)
            }
        }
        _ => (None, None, None),
    };

    let n = ladder.rows.len();
    let mut row_cum_bid = vec![0.0; n];
    let mut row_cum_ask = vec![0.0; n];

    // Ladder rows are ordered highest price first.
    // Bids rest at/below best bid -> accumulate top-down (from highest bid downward).
    let mut cum_bid = 0.0;
    let mut cum_bid_notional = 0.0;
    let mut bids = Vec::new();
    for (i, row) in ladder.rows.iter().enumerate() {
        let size = finite_pos(row.bid);
        if size > 0.0 {
            cum_bid += size;
            let px = row.price.as_f64();
            let notional = if px.is_finite() && px > 0.0 {
                size * px
            } else {
                0.0
            };
            cum_bid_notional += notional;
            row_cum_bid[i] = cum_bid;
            bids.push(DepthCurvePoint {
                price: row.price,
                size,
                cumulative: cum_bid,
                notional,
                cumulative_notional: cum_bid_notional,
                fill_ratio: 0.0,
            });
        }
    }

    // Asks rest at/above best ask -> accumulate bottom-up (from lowest ask upward).
    let mut cum_ask = 0.0;
    let mut cum_ask_notional = 0.0;
    let mut asks = Vec::new();
    for (i, row) in ladder.rows.iter().enumerate().rev() {
        let size = finite_pos(row.ask);
        if size > 0.0 {
            cum_ask += size;
            let px = row.price.as_f64();
            let notional = if px.is_finite() && px > 0.0 {
                size * px
            } else {
                0.0
            };
            cum_ask_notional += notional;
            row_cum_ask[i] = cum_ask;
            asks.push(DepthCurvePoint {
                price: row.price,
                size,
                cumulative: cum_ask,
                notional,
                cumulative_notional: cum_ask_notional,
                fill_ratio: 0.0,
            });
        }
    }

    let max_row_cum = cum_bid.max(cum_ask);
    if max_row_cum > 0.0 && max_row_cum.is_finite() {
        for pt in &mut bids {
            pt.fill_ratio = (pt.cumulative / max_row_cum).clamp(0.0, 1.0);
        }
        for pt in &mut asks {
            pt.fill_ratio = (pt.cumulative / max_row_cum).clamp(0.0, 1.0);
        }
    }

    let total = cum_bid + cum_ask;
    let (bid_imbalance_pct, ask_imbalance_pct, has_liquidity) =
        if total > 0.0 && total.is_finite() {
            let bid_pct = ((cum_bid / total) * 100.0).clamp(0.0, 100.0);
            let ask_pct = (100.0 - bid_pct).clamp(0.0, 100.0);
            (bid_pct, ask_pct, true)
        } else {
            (50.0, 50.0, false)
        };

    DepthBreakdown {
        metrics: DepthMetrics {
            best_bid,
            best_ask,
            mid_price,
            spread,
            spread_bps,
            total_bid_size: cum_bid,
            total_ask_size: cum_ask,
            bid_imbalance_pct,
            ask_imbalance_pct,
            has_liquidity,
        },
        row_cum_bid,
        row_cum_ask,
        max_row_cum,
        bids,
        asks,
    }
}
