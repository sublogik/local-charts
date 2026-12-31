//! Continuous futures adjustment (as-traded vs. back-adjusted) and daily close basis
//! (last trade vs. official exchange settlement).
//!
//! Pure domain types and deterministic rollover math with no network, async, drawing or
//! localization dependencies so both `local-charts-market` and the app share one source of truth.

use crate::Kline;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// How a continuous futures chart handles contract rollovers.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContinuousAdjustment {
    /// Unadjusted front-contract prices as traded, keeping rollover gaps visible.
    #[default]
    AsTraded,
    /// Historical segments before each roll are shifted additively by the roll spread so
    /// prices and indicators stay continuous across contract changes while the current
    /// front contract stays at its live traded prices.
    BackAdjusted,
}

impl ContinuousAdjustment {
    pub const ALL: [Self; 2] = [Self::AsTraded, Self::BackAdjusted];

    pub const fn is_as_traded(&self) -> bool {
        matches!(self, Self::AsTraded)
    }

    pub const fn is_back_adjusted(&self) -> bool {
        matches!(self, Self::BackAdjusted)
    }

    /// Stable, ASCII cache/storage tag so the two views never share a cache entry.
    pub const fn cache_tag(self) -> &'static str {
        match self {
            Self::AsTraded => "as_traded",
            Self::BackAdjusted => "back_adjusted",
        }
    }
}

/// Which closing price futures daily (and coarser folded) bars use when the provider
/// supplies both official exchange settlement and last-trade closes.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseBasis {
    /// Close daily bars on the last traded price of the session.
    #[default]
    LastTrade,
    /// Close daily bars on the official exchange settlement price.
    Settlement,
}

impl CloseBasis {
    pub const ALL: [Self; 2] = [Self::LastTrade, Self::Settlement];

    pub const fn is_last_trade(&self) -> bool {
        matches!(self, Self::LastTrade)
    }

    pub const fn is_settlement(&self) -> bool {
        matches!(self, Self::Settlement)
    }

    /// Stable, ASCII cache/storage tag so the two close bases never share a cache entry.
    pub const fn cache_tag(self) -> &'static str {
        match self {
            Self::LastTrade => "last_trade",
            Self::Settlement => "settlement",
        }
    }
}

/// One dated futures contract's historical bars in delivery order.
#[derive(Clone, Debug, PartialEq)]
pub struct ContractLeg {
    /// Contract local symbol (e.g., `"ESH6"`, `"ESM6"`).
    pub symbol: String,
    /// Expiry / last trading date as `YYYYMMDD` (used to order legs oldest first).
    pub expiry: u32,
    /// Ordered bars of this dated contract (oldest first).
    pub bars: Vec<Kline>,
}

/// How the stitcher picks the bar where the continuous series switches from one dated
/// contract to the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RollRule {
    /// Switch after the first overlapping bar where the incoming contract's finite volume
    /// exceeds the expiring contract's volume; fall back to the expiring contract's last bar.
    Volume,
    /// Switch right after the expiring contract's last bar.
    LastBar,
    /// Switch at explicit target timestamps (one per consecutive pair, oldest first).
    AtTimes(Vec<i64>),
}

/// One rollover boundary between an expiring contract and the incoming front contract.
#[derive(Clone, Debug, PartialEq)]
pub struct Rollover {
    /// `open_time` of the first bar taken from `to`.
    pub at_ms: i64,
    /// `open_time` of the overlapping bar where `gap` was measured, when both contracts
    /// traded on that bar.
    pub reference_ms: Option<i64>,
    /// Expiring contract symbol.
    pub from: String,
    /// Incoming contract symbol.
    pub to: String,
    /// Additive roll spread (`incoming_close - expiring_close`) added to all bars strictly
    /// before `at_ms` under [`ContinuousAdjustment::BackAdjusted`].
    pub gap: f64,
}

/// A stitched continuous futures series and the roll boundaries discovered between legs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContinuousSeries {
    pub bars: Vec<Kline>,
    pub rollovers: Vec<Rollover>,
    /// Symbol of the dated contract leg that supplied the newest bar in `bars`.
    pub active_symbol: Option<String>,
}

/// Replaces a daily bar's close with an official settlement price while preserving OHLC
/// invariants (`high >= open.max(close)` and `low <= open.min(close)`) and leaving volume
/// and timestamps untouched.
pub fn apply_settlement_close(bar: &Kline, settlement: f64) -> Kline {
    if !settlement.is_finite() {
        return bar.clone();
    }
    Kline {
        open_time: bar.open_time,
        close_time: bar.close_time,
        open: bar.open,
        high: bar.high.max(settlement),
        low: bar.low.min(settlement),
        close: settlement,
        volume: bar.volume,
    }
}

/// Shifts a single bar's OHLC prices by `offset`, leaving volume and timestamps intact.
pub fn shift_bar(bar: &Kline, offset: f64) -> Kline {
    if offset == 0.0 || !offset.is_finite() {
        return bar.clone();
    }
    Kline {
        open_time: bar.open_time,
        close_time: bar.close_time,
        open: bar.open + offset,
        high: bar.high + offset,
        low: bar.low + offset,
        close: bar.close + offset,
        volume: bar.volume,
    }
}

/// Applies additive Panama back-adjustment from `rollovers` to any bar series (daily or
/// intraday). Every bar strictly before `roll.at_ms` accumulates `roll.gap`; bars on or
/// after the last rollover (the current front contract) have zero shift.
pub fn back_adjust_bars(bars: &[Kline], rollovers: &[Rollover]) -> Vec<Kline> {
    if bars.is_empty() || rollovers.is_empty() {
        return bars.to_vec();
    }
    let mut ordered: Vec<&Rollover> = rollovers.iter().collect();
    ordered.sort_by_key(|roll| roll.at_ms);

    // Precompute suffix sums of gaps from newest roll to oldest so each bar looks up
    // its cumulative shift in O(log R).
    let mut suffix = vec![0.0; ordered.len() + 1];
    for (index, roll) in ordered.iter().enumerate().rev() {
        suffix[index] = suffix[index + 1] + if roll.gap.is_finite() { roll.gap } else { 0.0 };
    }

    bars.iter()
        .map(|bar| {
            // First roll with `roll.at_ms > bar.open_time` starts the suffix of future rolls.
            let first_future = ordered.partition_point(|roll| roll.at_ms <= bar.open_time);
            shift_bar(bar, suffix[first_future])
        })
        .collect()
}

/// Stitches consecutive dated futures contracts into either an as-traded or an additively
/// back-adjusted continuous series.
///
/// Legs are ordered by `(expiry, symbol)`, empty legs are ignored, and each leg's bars are
/// sorted and deduplicated by `open_time`. The newest leg (current front contract) always
/// has zero shift under back-adjustment.
pub fn stitch_continuous(
    legs: &[ContractLeg],
    rule: RollRule,
    adjustment: ContinuousAdjustment,
) -> ContinuousSeries {
    let mut sorted: Vec<ContractLeg> = legs
        .iter()
        .filter(|leg| !leg.bars.is_empty())
        .cloned()
        .collect();
    if sorted.is_empty() {
        return ContinuousSeries::default();
    }
    for leg in &mut sorted {
        leg.bars.sort_by_key(|bar| bar.open_time);
        leg.bars.dedup_by_key(|bar| bar.open_time);
    }
    sorted.sort_by(|a, b| (a.expiry, a.symbol.as_str()).cmp(&(b.expiry, b.symbol.as_str())));

    if sorted.len() == 1 {
        let only = sorted.into_iter().next().unwrap();
        return ContinuousSeries {
            active_symbol: Some(only.symbol),
            bars: only.bars,
            rollovers: Vec::new(),
        };
    }

    let explicit_times = match &rule {
        RollRule::AtTimes(times) => Some(times.as_slice()),
        _ => None,
    };

    let mut active_legs: Vec<(usize, i64)> = vec![(0, sorted[0].bars[0].open_time)];
    let mut rollovers = Vec::new();
    let mut cursor_ms = sorted[0].bars[0].open_time;

    for next_index in 1..sorted.len() {
        let prev_index = active_legs.last().unwrap().0;
        let prev = &sorted[prev_index];
        let next = &sorted[next_index];

        let target = explicit_times.and_then(|times| times.get(next_index - 1).copied());
        let Some(roll) = find_rollover(prev, next, cursor_ms, &rule, target) else {
            // `next` has no bar strictly after `cursor_ms`; skip it.
            continue;
        };

        cursor_ms = roll.at_ms;
        rollovers.push(roll);
        active_legs.push((next_index, cursor_ms));
    }

    let mut stitched = Vec::new();
    let mut active_symbol = None;
    for (seg_idx, &(leg_idx, start_ms)) in active_legs.iter().enumerate() {
        let end_ms = active_legs.get(seg_idx + 1).map(|&(_, next_start)| next_start);
        let leg = &sorted[leg_idx];
        let mut pushed = false;
        for bar in &leg.bars {
            if bar.open_time < start_ms {
                continue;
            }
            if end_ms.is_some_and(|end| bar.open_time >= end) {
                break;
            }
            stitched.push(bar.clone());
            pushed = true;
        }
        if pushed {
            active_symbol = Some(leg.symbol.clone());
        }
    }

    let bars = match adjustment {
        ContinuousAdjustment::AsTraded => stitched,
        ContinuousAdjustment::BackAdjusted => back_adjust_bars(&stitched, &rollovers),
    };

    ContinuousSeries {
        bars,
        rollovers,
        active_symbol,
    }
}

/// Computes the exact roll boundary and spread between `prev` and `next` starting from
/// `prev_start_ms`.
fn find_rollover(
    prev: &ContractLeg,
    next: &ContractLeg,
    prev_start_ms: i64,
    rule: &RollRule,
    explicit_at: Option<i64>,
) -> Option<Rollover> {
    let next_by_time: HashMap<i64, &Kline> = next
        .bars
        .iter()
        .map(|bar| (bar.open_time, bar))
        .collect();
    let prev_slice: Vec<&Kline> = prev
        .bars
        .iter()
        .filter(|bar| bar.open_time >= prev_start_ms)
        .collect();
    if prev_slice.is_empty() {
        return None;
    }

    let at_ms = match rule {
        RollRule::AtTimes(_) => {
            let target = explicit_at?;
            next.bars
                .iter()
                .find(|bar| bar.open_time >= target && bar.open_time > prev_start_ms)
                .map(|bar| bar.open_time)?
        }
        RollRule::Volume => {
            let crossover = prev_slice.iter().find(|p| {
                next_by_time.get(&p.open_time).is_some_and(|n| {
                    p.volume.is_finite() && n.volume.is_finite() && n.volume > p.volume
                })
            });
            if let Some(cross_bar) = crossover {
                // Roll right after the crossover bar so the roll spread is measured on
                // that bar's overlapping close; if no bar follows in `next`, roll on it.
                next.bars
                    .iter()
                    .find(|bar| bar.open_time > cross_bar.open_time)
                    .map(|bar| bar.open_time)
                    .or_else(|| {
                        (cross_bar.open_time > prev_start_ms).then_some(cross_bar.open_time)
                    })?
            } else {
                let last_prev = prev_slice.last()?.open_time;
                next.bars
                    .iter()
                    .find(|bar| bar.open_time > last_prev)
                    .map(|bar| bar.open_time)?
            }
        }
        RollRule::LastBar => {
            let last_prev = prev_slice.last()?.open_time;
            next.bars
                .iter()
                .find(|bar| bar.open_time > last_prev)
                .map(|bar| bar.open_time)?
        }
    };

    // Measure the roll spread on the last overlapping bar strictly before `at_ms`.
    let prev_before: Vec<&Kline> = prev_slice
        .iter()
        .copied()
        .filter(|bar| bar.open_time < at_ms)
        .collect();
    if let Some((ref_prev, ref_next)) = prev_before.iter().rev().find_map(|p| {
        let n = next_by_time.get(&p.open_time)?;
        Some((*p, *n))
    }) {
        return Some(Rollover {
            at_ms,
            reference_ms: Some(ref_prev.open_time),
            from: prev.symbol.clone(),
            to: next.symbol.clone(),
            gap: ref_next.close - ref_prev.close,
        });
    }

    // If both contracts share a bar exactly at `at_ms`, compare their opens at the handoff.
    if let (Some(p_at), Some(n_at)) = (
        prev.bars.iter().find(|bar| bar.open_time == at_ms),
        next_by_time.get(&at_ms),
    ) {
        return Some(Rollover {
            at_ms,
            reference_ms: Some(at_ms),
            from: prev.symbol.clone(),
            to: next.symbol.clone(),
            gap: n_at.open - p_at.open,
        });
    }

    // Disjoint bars with no overlapping timestamp: measure open-minus-prior-close.
    let last_prev = prev_before.last().or_else(|| prev_slice.last())?;
    let first_next = next_by_time.get(&at_ms)?;
    Some(Rollover {
        at_ms,
        reference_ms: None,
        from: prev.symbol.clone(),
        to: next.symbol.clone(),
        gap: first_next.open - last_prev.close,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn bar(day: i64, open: f64, high: f64, low: f64, close: f64, volume: f64) -> Kline {
        Kline {
            open_time: day * DAY,
            close_time: (day + 1) * DAY - 1,
            open,
            high,
            low,
            close,
            volume,
        }
    }

    fn sma(values: &[f64], period: usize) -> Vec<Option<f64>> {
        (0..values.len())
            .map(|i| {
                if i + 1 < period {
                    None
                } else {
                    let sum: f64 = values[i + 1 - period..=i].iter().sum();
                    Some(sum / period as f64)
                }
            })
            .collect()
    }

    fn true_range(bars: &[Kline], index: usize) -> f64 {
        let b = &bars[index];
        let hl = b.high - b.low;
        if index == 0 {
            hl
        } else {
            let prev_close = bars[index - 1].close;
            hl.max((b.high - prev_close).abs())
                .max((b.low - prev_close).abs())
        }
    }

    #[test]
    fn contango_rollover_preserves_ohlc_volume_and_eliminates_roll_gap_jump() {
        // Two dated contracts with a constant +25.0 contango spread and +2.0/day underlying trend.
        // Volume crosses over on day 3 (next volume 400 > prev volume 200), so day 4 is first
        // bar of ESM6 and day 3 is the exact roll reference.
        let leg1 = ContractLeg {
            symbol: "ESH6".into(),
            expiry: 20260320,
            bars: vec![
                bar(1, 4994.0, 4998.0, 4992.0, 4996.0, 500.0),
                bar(2, 4996.0, 5000.0, 4994.0, 4998.0, 450.0),
                bar(3, 4998.0, 5002.0, 4996.0, 5000.0, 200.0),
                bar(4, 5000.0, 5004.0, 4998.0, 5002.0, 50.0),
            ],
        };
        let leg2 = ContractLeg {
            symbol: "ESM6".into(),
            expiry: 20260619,
            bars: vec![
                bar(2, 5021.0, 5025.0, 5019.0, 5023.0, 120.0),
                bar(3, 5023.0, 5027.0, 5021.0, 5025.0, 400.0),
                bar(4, 5025.0, 5029.0, 5023.0, 5027.0, 600.0),
                bar(5, 5027.0, 5031.0, 5025.0, 5029.0, 650.0),
            ],
        };

        let raw = stitch_continuous(&[leg1.clone(), leg2.clone()], RollRule::Volume, ContinuousAdjustment::AsTraded);
        let adj = stitch_continuous(&[leg1.clone(), leg2.clone()], RollRule::Volume, ContinuousAdjustment::BackAdjusted);

        assert_eq!(raw.rollovers.len(), 1);
        assert_eq!(raw.rollovers[0].at_ms, 4 * DAY);
        assert_eq!(raw.rollovers[0].reference_ms, Some(3 * DAY));
        assert_eq!(raw.rollovers[0].gap, 25.0);
        assert_eq!(raw.rollovers, adj.rollovers);

        // As-traded bars match the exact dated contract bars on each side of the roll.
        assert_eq!(raw.bars.len(), 5);
        assert_eq!(raw.bars[0..3], leg1.bars[0..3]);
        assert_eq!(raw.bars[3..5], leg2.bars[2..4]);

        // Back-adjusted front contract bars are completely untouched.
        assert_eq!(adj.bars[3..5], leg2.bars[2..4]);

        // Back-adjusted prior bars are shifted by +25.0 with identical OHLC geometry & volume.
        for i in 0..3 {
            assert_eq!(adj.bars[i].open, raw.bars[i].open + 25.0);
            assert_eq!(adj.bars[i].high, raw.bars[i].high + 25.0);
            assert_eq!(adj.bars[i].low, raw.bars[i].low + 25.0);
            assert_eq!(adj.bars[i].close, raw.bars[i].close + 25.0);
            assert_eq!(adj.bars[i].volume, raw.bars[i].volume);
            assert_eq!(adj.bars[i].open_time, raw.bars[i].open_time);
            assert_eq!(adj.bars[i].close_time, raw.bars[i].close_time);
            assert!(adj.bars[i].high >= adj.bars[i].open.max(adj.bars[i].close));
            assert!(adj.bars[i].low <= adj.bars[i].open.min(adj.bars[i].close));
        }

        // Across the rollover boundary (index 2 -> 3):
        // As-traded sees an artificial +27.0 jump and TR = 29.0.
        assert_eq!(raw.bars[3].close - raw.bars[2].close, 27.0);
        assert_eq!(true_range(&raw.bars, 3), 29.0);
        // Back-adjusted sees the exact +2.0 underlying move and TR = 6.0 (same as leg2's own TR!).
        assert_eq!(adj.bars[3].close - adj.bars[2].close, 2.0);
        assert_eq!(true_range(&adj.bars, 3), true_range(&leg2.bars, 2));

        // 3-bar SMA stays strictly linear (+2.0/day) on back-adjusted, unlike as-traded.
        let adj_closes: Vec<f64> = adj.bars.iter().map(|b| b.close).collect();
        let adj_sma = sma(&adj_closes, 3);
        assert_eq!(adj_sma[2], Some(5023.0));
        assert_eq!(adj_sma[3], Some(5025.0));
        assert_eq!(adj_sma[4], Some(5027.0));
    }

    #[test]
    fn multiple_rolls_with_mixed_contango_and_backwardation_accumulate_backwards_from_front() {
        // C1 -> C2 roll gap = +20.0 (contango), C2 -> C3 roll gap = -12.0 (backwardation).
        // Cumulative shifts: C3 = 0.0, C2 = -12.0, C1 = +20.0 + (-12.0) = +8.0.
        let c1 = ContractLeg {
            symbol: "CLH6".into(),
            expiry: 20260220,
            bars: vec![
                bar(1, 70.0, 71.0, 69.0, 70.0, 300.0),
                bar(2, 70.0, 72.0, 70.0, 71.0, 100.0), // roll 1 ref: C2(2) - C1(2) = 91 - 71 = +20
            ],
        };
        let c2 = ContractLeg {
            symbol: "CLJ6".into(),
            expiry: 20260320,
            bars: vec![
                bar(2, 90.0, 92.0, 90.0, 91.0, 400.0),
                bar(3, 91.0, 93.0, 90.5, 92.0, 500.0),
                bar(4, 92.0, 94.0, 91.5, 93.0, 150.0), // roll 2 ref: C3(4) - C2(4) = 81 - 93 = -12
            ],
        };
        let c3 = ContractLeg {
            symbol: "CLK6".into(),
            expiry: 20260420,
            bars: vec![
                bar(4, 80.0, 82.0, 79.5, 81.0, 500.0),
                bar(5, 81.0, 83.0, 80.5, 82.0, 600.0),
            ],
        };

        // Pass out of order to verify expiry sorting.
        let adj = stitch_continuous(
            &[c3.clone(), c1.clone(), c2.clone()],
            RollRule::Volume,
            ContinuousAdjustment::BackAdjusted,
        );
        assert_eq!(adj.rollovers.len(), 2);
        assert_eq!(adj.rollovers[0].gap, 20.0);
        assert_eq!(adj.rollovers[1].gap, -12.0);
        assert_eq!(adj.bars.len(), 5);

        // C1 segment (days 1, 2): shifted by +8.0 -> closes 78.0, 79.0.
        assert_eq!(adj.bars[0].close, 78.0);
        assert_eq!(adj.bars[1].close, 79.0);
        // C2 segment (days 3, 4): shifted by -12.0 -> closes 80.0, 81.0.
        assert_eq!(adj.bars[2].close, 80.0);
        assert_eq!(adj.bars[3].close, 81.0);
        // C3 segment (day 5, front): unshifted -> close 82.0.
        assert_eq!(adj.bars[4].close, 82.0);

        // Daily close-to-close changes are +1.0 across EVERY single bar, including both rolls!
        for pair in adj.bars.windows(2) {
            assert_eq!(pair[1].close - pair[0].close, 1.0);
        }
    }

    #[test]
    fn additive_back_adjustment_handles_negative_prices_and_nan_volumes_cleanly() {
        let c1 = ContractLeg {
            symbol: "CLK0".into(),
            expiry: 20200421,
            bars: vec![bar(1, -10.0, -5.0, -37.63, -37.63, f64::NAN)],
        };
        let c2 = ContractLeg {
            symbol: "CLM0".into(),
            expiry: 20200519,
            bars: vec![
                bar(1, 21.0, 22.0, 20.0, 20.43, f64::NAN),
                bar(2, 20.43, 21.5, 19.0, 21.0, f64::NAN),
            ],
        };
        let adj = stitch_continuous(
            &[c1, c2],
            RollRule::LastBar,
            ContinuousAdjustment::BackAdjusted,
        );
        assert_eq!(adj.rollovers.len(), 1);
        assert!((adj.rollovers[0].gap - 58.06).abs() < 1e-9);
        assert!((adj.bars[0].close - 20.43).abs() < 1e-9);
        assert!(adj.bars[0].volume.is_nan());
        assert_eq!(adj.bars[1].close, 21.0);
    }

    #[test]
    fn settlement_close_updates_close_and_preserves_ohlc_invariants() {
        let traded = bar(10, 5000.0, 5010.0, 4990.0, 5008.0, 1234.0);
        // Inside range: high/low untouched.
        let settled_inside = apply_settlement_close(&traded, 5002.5);
        assert_eq!(settled_inside.close, 5002.5);
        assert_eq!((settled_inside.high, settled_inside.low), (5010.0, 4990.0));
        assert_eq!(settled_inside.volume, 1234.0);
        // Above high: high expands to maintain invariant.
        let settled_above = apply_settlement_close(&traded, 5012.0);
        assert_eq!(settled_above.close, 5012.0);
        assert_eq!(settled_above.high, 5012.0);
        // Below low: low expands to maintain invariant.
        let settled_below = apply_settlement_close(&traded, 4988.0);
        assert_eq!(settled_below.close, 4988.0);
        assert_eq!(settled_below.low, 4988.0);
        // Non-finite settlement is ignored safely.
        assert_eq!(apply_settlement_close(&traded, f64::NAN), traded);
    }

    #[test]
    fn back_adjust_bars_shifts_intraday_series_across_roll_boundaries() {
        let bars = vec![
            Kline {
                open_time: 100,
                close_time: 199,
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.5,
                volume: 10.0,
            },
            Kline {
                open_time: 200,
                close_time: 299,
                open: 110.5,
                high: 112.0,
                low: 110.0,
                close: 111.0,
                volume: 20.0,
            },
            Kline {
                open_time: 300,
                close_time: 399,
                open: 111.0,
                high: 112.0,
                low: 110.5,
                close: 111.5,
                volume: 30.0,
            },
        ];
        let rolls = vec![Rollover {
            at_ms: 200,
            reference_ms: Some(100),
            from: "ESH6".into(),
            to: "ESM6".into(),
            gap: 10.0,
        }];
        let adjusted = back_adjust_bars(&bars, &rolls);
        assert_eq!(adjusted[0].close, 110.5);
        assert_eq!(adjusted[0].volume, 10.0);
        assert_eq!(adjusted[1], bars[1]);
        assert_eq!(adjusted[2], bars[2]);
    }
}
