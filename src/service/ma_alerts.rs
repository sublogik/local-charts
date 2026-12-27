//! Local dynamic moving-average alerts (`ma_alerts.v1`).
//!
//! Stored separately from synced price alerts so existing alert snapshots, CloudKit sync, and MCP
//! schemas remain 100% unchanged. Evaluated purely from already-cached daily moving averages
//! (`levels::cached`, repriced in-place with `MovingAverages::marked`) and fresh regular-session
//! quotes — zero extra provider requests, and delayed/untimed/close-only IBKR quotes never fire.

use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service::screener::levels;
use local_charts_market_core::market::session;
use local_charts_market_core::screener::MovingAverages;
use local_charts_market_core::{DataSource, InstrumentId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const SETTING_KEY: &str = "ma_alerts.v1";

/// Returns a 12-bit mask of which moving-average rows currently have an active alert for this stock.
pub fn active_mask(rules: &[MaAlertRule], source: DataSource, symbol: &str) -> u16 {
    let mut mask = 0u16;
    for rule in rules {
        if rule.source == source && rule.symbol.eq_ignore_ascii_case(symbol) && rule.ma_index < 12 {
            mask |= 1u16 << rule.ma_index;
        }
    }
    mask
}

/// Toggles an alert rule for `(source, symbol, ma_index)`.
/// Returns `true` when a rule was added, `false` when an existing rule was removed.
pub fn toggle_rule(
    rules: &mut Vec<MaAlertRule>,
    source: DataSource,
    symbol: &str,
    ma_index: u8,
    within_pct: f64,
) -> bool {
    if ma_index >= 12 {
        return false;
    }
    if let Some(pos) = rules.iter().position(|r| {
        r.source == source && r.symbol.eq_ignore_ascii_case(symbol) && r.ma_index == ma_index
    }) {
        rules.remove(pos);
        return false;
    }
    let id = rules
        .iter()
        .map(|r| r.id)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    rules.push(MaAlertRule {
        id,
        source,
        symbol: symbol.to_ascii_uppercase(),
        ma_index,
        within_pct,
    });
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaAlertRule {
    pub id: u64,
    pub source: DataSource,
    pub symbol: String,
    /// Index into `MovingAverages::levels` (`0..12`: 1D/1W/1M × 20/50/100/200).
    pub ma_index: u8,
    /// Alert when price enters within `within_pct`% of the MA (`0.0` = crossing only).
    pub within_pct: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Triggered {
    pub symbol: String,
    pub ma_index: u8,
    pub price: f64,
    pub ma_level: f64,
    pub distance_pct: f64,
}

#[derive(Default)]
pub struct Evaluator {
    last_side: HashMap<u64, i8>,
    last_inside: HashMap<u64, bool>,
}

impl Evaluator {
    /// Evaluates `rules` against live regular-session quotes and cached daily MA snapshots.
    /// Zero network calls.
    pub fn evaluate(
        &mut self,
        rules: &[MaAlertRule],
        quote_of: impl Fn(&InstrumentId) -> Option<WatchlistQuote>,
    ) -> Vec<Triggered> {
        let mut fired = Vec::new();
        for rule in rules {
            if rule.ma_index >= 12 || !rule.within_pct.is_finite() || rule.within_pct < 0.0 {
                continue;
            }
            let id = InstrumentId::new(rule.source, &rule.symbol);
            let Some(quote) = quote_of(&id) else {
                continue;
            };
            if !matches!(quote.freshness, Freshness::Live)
                || quote.delayed
                || quote.previous_close_only
            {
                continue;
            }
            let Some(price) = quote.shown().last.filter(|p| p.is_finite() && *p > 0.0) else {
                continue;
            };
            let Some(snapshot) = levels::cached(rule.source, &rule.symbol) else {
                continue;
            };
            let priced_ms = quote
                .extended
                .map_or(quote.timestamp_ms, |ext| Some(ext.regular_close_ms));
            let Some(priced_ms) = priced_ms else {
                continue;
            };
            if session::local_day(priced_ms) != snapshot.levels.day {
                continue;
            }
            if let Some(hit) = self.check_rule(rule, snapshot.levels, price) {
                fired.push(hit);
            }
        }
        fired
    }

    fn check_rule(
        &mut self,
        rule: &MaAlertRule,
        base: MovingAverages,
        price: f64,
    ) -> Option<Triggered> {
        let marked = base.marked(base.day, price)?;
        let distance = marked.distance(usize::from(rule.ma_index))?;
        let side: i8 = if distance.dollars > 0.0 {
            1
        } else if distance.dollars < 0.0 {
            -1
        } else {
            0
        };
        let inside = distance.percent.abs() <= rule.within_pct;
        let prev_side = self.last_side.insert(rule.id, side);
        let prev_inside = self.last_inside.insert(rule.id, inside);
        let crossed = prev_side.is_some_and(|prev| prev != 0 && side != prev);
        let entered = prev_inside == Some(false) && inside;
        if crossed || (rule.within_pct > 0.0 && entered) {
            Some(Triggered {
                symbol: rule.symbol.clone(),
                ma_index: rule.ma_index,
                price,
                ma_level: distance.level,
                distance_pct: distance.percent,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_ma_alert_fires_on_cross_and_approach_only_once() {
        let mut eval = Evaluator::default();
        let rule = MaAlertRule {
            id: 1,
            source: DataSource::Yahoo,
            symbol: "AAPL".to_owned(),
            ma_index: 0,
            within_pct: 0.5,
        };
        let base = MovingAverages {
            day: 100,
            close: 100.0,
            levels: [Some(100.0); 12],
        };
        // First observation seeds state (no spurious fire).
        assert!(eval.check_rule(&rule, base, 103.0).is_none());
        // Still outside 0.5% band.
        assert!(eval.check_rule(&rule, base, 101.0).is_none());
        // Enters within 0.5% of the MA -> fires once.
        let hit = eval.check_rule(&rule, base, 100.2).expect("approach hit");
        assert_eq!(hit.symbol, "AAPL");
        // Staying inside does not spam.
        assert!(eval.check_rule(&rule, base, 100.1).is_none());
        // Crossing below fires.
        let cross = eval.check_rule(&rule, base, 99.8).expect("cross hit");
        assert!(cross.distance_pct < 0.0);

        // Toggle adds and removes cleanly and tracks active bitmask.
        let mut rules = Vec::new();
        assert!(toggle_rule(&mut rules, DataSource::Yahoo, "aapl", 1, 0.25));
        assert_eq!(active_mask(&rules, DataSource::Yahoo, "AAPL"), 1 << 1);
        assert!(!toggle_rule(&mut rules, DataSource::Yahoo, "AAPL", 1, 0.25));
        assert_eq!(active_mask(&rules, DataSource::Yahoo, "AAPL"), 0);
    }
}
