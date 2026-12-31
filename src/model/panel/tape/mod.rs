//! Pure domain model for the Time & Sales (Live Tape / Taker Flow) grid panel
//! (`PanelKind::TimeAndSales`).
//!
//! Handles notional size filtering (`All | >=$10K | >=$50K | >=$250K | Custom`), cumulative
//! delta & buy/sell volume ratio calculations, block-print emphasis, and strict NaN/Inf safety.

#[cfg(test)]
mod tests;

use local_charts_market_core::depth::{Price, Trade};
use local_charts_market_core::taker_flow::Taker;
use serde::{Deserialize, Serialize};

/// Persisted `Panel.settings` key for `PanelKind::TimeAndSales`.
pub const TAPE_SETTINGS_KEY: &str = "time_and_sales";

/// Minimum notional trade filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MinNotional {
    #[default]
    All,
    TenK,
    FiftyK,
    TwoFiftyK,
    Custom(f64),
}

impl MinNotional {
    pub const PRESETS: [Self; 4] = [Self::All, Self::TenK, Self::FiftyK, Self::TwoFiftyK];

    /// Sanitized minimum notional threshold (always finite and `>= 0.0`).
    pub fn threshold(self) -> f64 {
        match self {
            Self::All => 0.0,
            Self::TenK => 10_000.0,
            Self::FiftyK => 50_000.0,
            Self::TwoFiftyK => 250_000.0,
            Self::Custom(v) if v.is_finite() && v > 0.0 => v,
            Self::Custom(_) => 0.0,
        }
    }

    /// Parses a user-typed notional threshold (`"25000"`, `"25k"`, `"1.5m"`, `"$50,000"`).
    pub fn parse_custom(input: &str) -> Option<Self> {
        let cleaned: String = input
            .trim()
            .replace([',', '$', '€', '£', ' '], "")
            .to_ascii_lowercase();
        if cleaned.is_empty() {
            return Some(Self::All);
        }
        let (num_part, mult) = if let Some(s) = cleaned.strip_suffix('b') {
            (s, 1_000_000_000.0)
        } else if let Some(s) = cleaned.strip_suffix('m') {
            (s, 1_000_000.0)
        } else if let Some(s) = cleaned.strip_suffix('k') {
            (s, 1_000.0)
        } else {
            (cleaned.as_str(), 1.0)
        };
        let parsed: f64 = num_part.parse().ok()?;
        let val = parsed * mult;
        if !val.is_finite() || val < 0.0 {
            return None;
        }
        if val == 0.0 {
            Some(Self::All)
        } else {
            Some(Self::Custom(val))
        }
    }
}

/// User preferences persisted in `Panel.settings`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TapeSettings {
    pub min_notional: MinNotional,
    /// When `true`, the tape freezes on its last snapshot and releases live stream demand.
    pub paused: bool,
}

/// One validated print ready for display in the Time & Sales grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapeRow {
    pub time_ms: i64,
    pub price: Price,
    pub size: f64,
    pub notional: f64,
    pub taker: Taker,
    /// Highlighted as a large institutional print.
    pub is_block: bool,
}

/// Aggregate aggression metrics across the visible tape window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapeStats {
    pub buy_volume: f64,
    pub sell_volume: f64,
    pub buy_notional: f64,
    pub sell_notional: f64,
    pub cumulative_delta_size: f64,
    pub cumulative_delta_notional: f64,
    pub buy_ratio_pct: f64,
    pub sell_ratio_pct: f64,
    pub total_trades: usize,
    pub filtered_trades: usize,
    pub has_volume: bool,
}

impl Default for TapeStats {
    fn default() -> Self {
        Self {
            buy_volume: 0.0,
            sell_volume: 0.0,
            buy_notional: 0.0,
            sell_notional: 0.0,
            cumulative_delta_size: 0.0,
            cumulative_delta_notional: 0.0,
            buy_ratio_pct: 50.0,
            sell_ratio_pct: 50.0,
            total_trades: 0,
            filtered_trades: 0,
            has_volume: false,
        }
    }
}

/// Filters raw prints by `min_notional`, drops any non-finite or non-positive records, tags block
/// prints, and computes cumulative delta and buy/sell volume ratio over the full valid tape.
pub fn summarize_tape(trades: &[Trade], min_notional: MinNotional) -> (Vec<TapeRow>, TapeStats) {
    let min_thresh = min_notional.threshold();
    let block_thresh = (min_thresh * 2.0).max(50_000.0);

    let mut rows = Vec::new();
    let mut buy_volume = 0.0;
    let mut sell_volume = 0.0;
    let mut buy_notional = 0.0;
    let mut sell_notional = 0.0;
    let mut total_trades = 0usize;

    for &trade in trades {
        let px = trade.price.as_f64();
        let size = trade.size;
        if !px.is_finite() || px <= 0.0 || !size.is_finite() || size <= 0.0 {
            continue;
        }
        let notional = px * size;
        if !notional.is_finite() || notional <= 0.0 {
            continue;
        }
        total_trades += 1;
        match trade.taker {
            Taker::Buy => {
                buy_volume += size;
                buy_notional += notional;
            }
            Taker::Sell => {
                sell_volume += size;
                sell_notional += notional;
            }
        }
        if notional >= min_thresh {
            rows.push(TapeRow {
                time_ms: trade.time_ms,
                price: trade.price,
                size,
                notional,
                taker: trade.taker,
                is_block: notional >= block_thresh,
            });
        }
    }

    let total_notional = buy_notional + sell_notional;
    let (buy_ratio_pct, sell_ratio_pct, has_volume) =
        if total_notional > 0.0 && total_notional.is_finite() {
            let buy_pct = ((buy_notional / total_notional) * 100.0).clamp(0.0, 100.0);
            let sell_pct = (100.0 - buy_pct).clamp(0.0, 100.0);
            (buy_pct, sell_pct, true)
        } else {
            (50.0, 50.0, false)
        };

    let stats = TapeStats {
        buy_volume,
        sell_volume,
        buy_notional,
        sell_notional,
        cumulative_delta_size: buy_volume - sell_volume,
        cumulative_delta_notional: buy_notional - sell_notional,
        buy_ratio_pct,
        sell_ratio_pct,
        total_trades,
        filtered_trades: rows.len(),
        has_volume,
    };

    (rows, stats)
}
