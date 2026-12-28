//! An immutable snapshot of one US listing's daily adjusted history. The chart and
//! its scripts must use the same revision, including days before the visible window.
use local_charts_market_core::market::bucket::{FoldPlan, Grid};
use local_charts_market_core::{Kline, Timeframe, VenueSymbol};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct AdjustedHistory {
    pub(crate) market: VenueSymbol,
    days: Arc<[Kline]>,
    truncated: bool,
}

/// A new revision replaces a Pine worker, even when the displayed closes happen
/// to agree. The older warm-up history may have changed after a distribution.
impl PartialEq for AdjustedHistory {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.days, &other.days)
    }
}

impl AdjustedHistory {
    pub(crate) fn new(market: VenueSymbol, rows: Vec<Kline>, requested: usize) -> Self {
        Self {
            market,
            truncated: rows.len() >= requested,
            days: rows.into(),
        }
    }

    /// Compare only on a worker, never in a chart's frame. Unreported volume is NaN.
    pub(crate) fn same_prices(&self, other: &Self) -> bool {
        self.market == other.market
            && self.truncated == other.truncated
            && self.days.len() == other.days.len()
            && self.days.iter().zip(other.days.iter()).all(|(a, b)| {
                a.open_time == b.open_time
                    && a.close_time == b.close_time
                    && a.open == b.open
                    && a.high == b.high
                    && a.low == b.low
                    && a.close == b.close
                    && (a.volume == b.volume || (a.volume.is_nan() && b.volume.is_nan()))
            })
    }

    pub(crate) fn supports(timeframe: Timeframe) -> bool {
        !timeframe.is_intraday()
            && FoldPlan::in_grid(Grid::UsEquities, timeframe, &[Timeframe::DAY_1]).is_some()
    }

    /// Aggregate already adjusted days. Scaling a whole week by its closing factor
    /// would get its open, high and low wrong when the ex-date falls midweek.
    pub(crate) fn candles(&self, timeframe: Timeframe, end_ms: i64) -> Option<Vec<Kline>> {
        if !Self::supports(timeframe) {
            return None;
        }
        let through = self.days.partition_point(|day| day.open_time < end_ms);
        let days = &self.days[..through];
        Some(if timeframe == Timeframe::DAY_1 {
            days.to_vec()
        } else {
            Grid::UsEquities.fold(days, timeframe, self.truncated)
        })
    }

    /// Keep the native labels (for example Alpaca's midnight in New York) and
    /// require a complete match by trading bucket. A short, stale or gapped second
    /// dataset must never silently put split-only prices on an adjusted chart.
    pub(crate) fn aligned(
        &self,
        timeframe: Timeframe,
        labels: &[(i64, i64)],
    ) -> Option<Vec<Kline>> {
        let first = labels.first()?.0;
        let bucket = |stamp| Grid::UsEquities.bucket_start_ms(timeframe, stamp);
        let mut bars = self.candles(timeframe, i64::MAX)?;
        bars.drain(..bars.partition_point(|bar| bar.open_time < bucket(first)));
        if bars.len() != labels.len() {
            return None;
        }
        for (adjusted, &(open, close)) in bars.iter_mut().zip(labels) {
            if adjusted.open_time != bucket(open) {
                return None;
            }
            adjusted.open_time = open;
            adjusted.close_time = close;
        }
        Some(bars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::DataSource;
    const DAY: i64 = 86_400_000;
    const MONDAY: i64 = 20_801 * DAY;

    fn history() -> AdjustedHistory {
        let days = [92., 93., 102., 103., 104.]
            .into_iter()
            .enumerate()
            .map(|(i, close)| {
                let open_time = MONDAY + i as i64 * DAY;
                Kline {
                    open_time,
                    close_time: open_time + DAY - 1,
                    open: close - 1.,
                    high: close + 2.,
                    low: close - 2.,
                    close,
                    volume: 20.,
                }
            })
            .collect();
        AdjustedHistory::new(VenueSymbol::new(DataSource::Alpaca, "AAPL"), days, 100)
    }

    #[test]
    fn adjusted_studies_and_charts_fold_daily_prices_before_combining_week_or_month() {
        let history = history();
        let native = MONDAY + 5 * 3_600_000;
        let weekly = history
            .aligned(Timeframe::WEEK_1, &[(native, native + 7 * DAY - 1)])
            .unwrap();
        let bar = &weekly[0];
        assert_eq!(bar.open_time, native);
        assert_eq!(
            (bar.open, bar.high, bar.low, bar.close, bar.volume),
            (91., 106., 90., 104., 100.)
        );
        let monthly = history
            .candles(Timeframe::MONTH_1, MONDAY + 2 * DAY)
            .unwrap();
        assert_eq!(
            (monthly[0].open, monthly[0].close, monthly[0].volume),
            (91., 93., 40.)
        );
        assert!(history.candles(Timeframe::MINUTE_1, i64::MAX).is_none());
    }

    #[test]
    fn adjusted_history_rejects_incomplete_coverage_and_retains_a_stable_revision() {
        let held = history();
        assert!(
            held.aligned(Timeframe::DAY_1, &[(MONDAY, MONDAY + DAY - 1)])
                .is_none()
        );
        let mut changed = history();
        assert!(held.same_prices(&changed));
        assert_eq!(held, held.clone());
        Arc::make_mut(&mut changed.days)[0].close -= 1.;
        assert!(!held.same_prices(&changed));
    }
}
