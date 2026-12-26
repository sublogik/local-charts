use super::{Field, Filters, Interval, Metric, Preset, Rule};
use crate::Kline;
use crate::calendar::{civil_from_days, days_from_civil};
use crate::market::session::{
    NIGHT_MS, PRE_MARKET_MS, bar_day, close_ms, is_trading_day, local_day, midnight_ms, open_ms,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Metrics {
    pub additional: BTreeMap<Metric, f64>,
    /// A missing reading here is significant. Never fall back to a shorter sibling.
    pub instances: BTreeMap<Field, Option<f64>>,
    pub performance: Performance,
    /// The same regular-session sample used for all daily statistics.
    pub averages: super::MovingAverages,
    pub trend: Option<[f64; 30]>,
    pub day: i64,
    pub price: f64,
    pub volume: f64,
    pub change: Option<f64>,
    pub gap: Option<f64>,
    pub gain: Option<f64>,
    pub below_high: Option<f64>,
    pub adr: Option<f64>,
    pub atr: Option<f64>,
    pub rsi: Option<f64>,
    pub average: Option<f64>,
    pub relative: Option<f64>,
    pub(super) previous: Option<f64>,
    pub(super) prior_high_20: Option<f64>,
    pub(super) ma20: Option<f64>,
    pub(super) ma20_past: Option<f64>,
    pub(super) ma50: Option<f64>,
    pub(super) range5: Option<f64>,
}

/// Anchor closes can be reused for a different last price on the same trading date.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Performance {
    anchors: [Option<f64>; 7],
}
impl Performance {
    pub const LABELS: [&'static str; 7] = ["1W", "1M", "3M", "6M", "1Y", "3Y", "5Y"];
    pub const MONTHS: [u16; 7] = [0, 1, 3, 6, 12, 36, 60];

    pub fn from_daily(rows: &[Kline]) -> Self {
        let Some(latest) = rows.last() else {
            return Self::default();
        };
        let day = bar_day(latest.open_time);
        let anchors = Self::MONTHS.map(|n| {
            let cutoff = if n == 0 {
                day - 7
            } else {
                months_ago(day, n.into())
            };
            Some(reference(rows, cutoff)?.0)
        });
        Self { anchors }
    }
    pub fn value(&self, index: usize, price: f64) -> Option<f64> {
        percent(price, self.anchors.get(index).copied().flatten()?)
    }
    pub fn index(r: Rule) -> Option<usize> {
        if r.interval == Interval::Week {
            return (r.period == 1).then_some(0);
        }
        Self::MONTHS.iter().position(|&n| n == r.period)
    }
    pub fn merge(&mut self, older: Self) {
        for (anchor, prior) in self.anchors.iter_mut().zip(older.anchors) {
            *anchor = anchor.or(prior);
        }
    }
}

fn reference(rows: &[Kline], cutoff: i64) -> Option<(f64, usize)> {
    let pos = rows.partition_point(|r| bar_day(r.open_time) <= cutoff);
    let bar = rows[..pos].last()?;
    (cutoff - bar_day(bar.open_time) <= 7 && bar.close.is_finite() && bar.close > 0.)
        .then_some((bar.close, pos))
}

fn percent(end: f64, start: f64) -> Option<f64> {
    (start > 0.0).then(|| (end - start) * 100.0 / start)
}

fn tail(rows: &[Kline], length: usize) -> Option<&[Kline]> {
    rows.get(rows.len().checked_sub(length)?..)
}

fn average(rows: &[Kline], n: usize, value: impl Fn(&Kline) -> f64) -> Option<f64> {
    Some(tail(rows, n)?.iter().map(value).sum::<f64>() / n as f64)
}

fn high(rows: &[Kline]) -> Option<f64> {
    rows.iter().map(|r| r.high).reduce(f64::max)
}

fn months_ago(day: i64, months: i64) -> i64 {
    let (year, month, date) = civil_from_days(day);
    let ym = year * 12 + month - 1 - months;
    let start = |ym: i64| days_from_civil(ym.div_euclid(12), ym.rem_euclid(12) + 1, 1);
    (start(ym) + date - 1).min(start(ym + 1) - 1)
}

/// Seed Wilder's running mean with the first full window.
fn wilder(period: usize, samples: impl Iterator<Item = f64>) -> Option<f64> {
    let mut mean = 0.0;
    let mut count = 0;
    for value in samples {
        count += 1;
        mean += (value - mean) / count.min(period) as f64;
    }
    (count >= period).then_some(mean)
}

fn atr(rows: &[Kline], n: usize) -> Option<f64> {
    wilder(
        n,
        rows.iter().enumerate().map(|(i, row)| {
            let prev = i.checked_sub(1).map_or(row.open, |j| rows[j].close);
            row.high.max(prev) - row.low.min(prev)
        }),
    )
}

fn rsi(rows: &[Kline], period: usize) -> Option<f64> {
    let changes = || rows.windows(2).map(|pair| pair[1].close - pair[0].close);
    let gains = wilder(period, changes().map(|v| v.max(0.0)))?;
    let losses = wilder(period, changes().map(|v| (-v).max(0.0)))?;
    if gains + losses == 0.0 {
        None
    } else {
        Some(100.0 * (gains / (gains + losses)))
    }
}

fn valid(b: &Kline) -> bool {
    [b.open, b.high, b.low, b.close, b.volume]
        .iter()
        .all(|v| v.is_finite())
        && b.low > 0.0
        && b.high >= b.low
        && b.volume >= 0.0
        && (b.low..=b.high).contains(&b.close)
        && (b.low..=b.high).contains(&b.open)
}

/// Calendar buckets use the same New York trading dates and Monday week
/// boundaries as the fixed averages. A holiday never shortens a lookback.
fn aggregate(rows: &[Kline], interval: Interval) -> Vec<Kline> {
    let mut out = Vec::<Kline>::new();
    let mut previous = None;
    for row in rows {
        let day = bar_day(row.open_time);
        let key = match interval {
            Interval::Day => day,
            Interval::Week => (day + 3).div_euclid(7),
            Interval::Month => {
                let (y, m, _) = civil_from_days(day);
                y * 12 + m - 1
            }
        };
        if previous == Some(key)
            && let Some(latest) = out.last_mut()
        {
            latest.absorb(row);
        } else {
            out.push(row.clone());
            previous = Some(key);
        }
    }
    out
}
impl Metrics {
    /// Regular-session daily candles in ascending trading-date order, with the latest
    /// partial day included when available. A short series cannot pass a long-horizon rule.
    pub fn calculate(rows: &[Kline], months: i64) -> Option<Self> {
        Self::configured(rows, months, months, |id| {
            id.suggested(Preset::SixMonths).period.into()
        })
    }
    pub fn for_screen(rows: &[Kline], preset: Preset, filters: &Filters) -> Option<Self> {
        if !filters.valid(preset) {
            return None;
        }
        let period = |id| filters.period(preset, id);
        let mut data = Self::configured(rows, preset.months(), preset.months(), period)?;
        data.studies(rows, preset, filters, Interval::Day);
        data.longer_studies(rows, preset, filters);
        Some(data)
    }

    /// Merge older bars without re-seeding the daily EMA, RSI or ATR. The last
    /// daily close and date must be identical to the first pass.
    pub fn extend_history(
        &mut self,
        rows: &[Kline],
        preset: Preset,
        filters: &Filters,
    ) -> Option<()> {
        let last = rows.last()?;
        if !filters.valid(preset)
            || self.day != bar_day(last.open_time)
            || self.price != last.close
            || !rows.iter().all(valid)
            || !rows
                .windows(2)
                .all(|p| bar_day(p[0].open_time) < bar_day(p[1].open_time))
        {
            return None;
        }
        self.averages = super::MovingAverages::from_daily(rows)?;
        self.performance.merge(Performance::from_daily(rows));
        self.longer_studies(rows, preset, filters);
        Some(())
    }

    fn longer_studies(&mut self, rows: &[Kline], preset: Preset, filters: &Filters) {
        for (id, r) in filters.active(preset).filter(|(id, _)| id.months()) {
            let cutoff = if r.interval == Interval::Week {
                self.day - i64::from(r.period) * 7
            } else {
                months_ago(self.day, r.period.into())
            };
            let value = reference(rows, cutoff).and_then(|(anchor, pos)| {
                if id == Metric::Return {
                    percent(self.price, anchor)
                } else {
                    percent(self.price, high(&rows[pos..])?).map(|v| -v)
                }
            });
            if filters
                .rule(preset, id)
                .is_some_and(|base| base.field(id) == r.field(id))
            {
                if id == Metric::Return {
                    self.gain = value;
                } else {
                    self.below_high = value;
                }
            } else {
                self.instances.insert(r.field(id), value);
            }
        }
        for interval in [Interval::Week, Interval::Month] {
            if filters
                .active(preset)
                .any(|(id, r)| !id.months() && r.interval == interval)
            {
                self.studies(&aggregate(rows, interval), preset, filters, interval);
            }
        }
    }

    fn studies(&mut self, rows: &[Kline], preset: Preset, filters: &Filters, interval: Interval) {
        use Metric::*;
        let Some((last, prior)) = rows.split_last() else {
            return;
        };
        for (id, rule) in filters.active(preset).filter(|(id, r)| {
            !id.financial() && !id.months() && r.interval == interval && (id.extra() || id.days())
        }) {
            let main = filters
                .rule(preset, id)
                .is_some_and(|base| base.field(id) == rule.field(id));
            if main && !id.extra() && interval == Interval::Day {
                continue;
            }
            let n = usize::from(rule.period);
            let value = match id {
                Adr => average(rows, n, |r| (r.high - r.low) * 100.0 / r.low),
                Rsi => rsi(rows, n),
                Atr => atr(rows, n),
                AverageVolume => average(prior, n, |b| b.volume),
                Relative => average(prior, n, |b| b.volume)
                    .filter(|&v| v > 0.)
                    .map(|v| last.volume / v),
                Range => tail(rows, n)
                    .and_then(|r| percent(high(r)?, r.iter().map(|v| v.low).reduce(f64::min)?)),
                Breakout => tail(prior, n).and_then(high),
                _ => super::technical::value(id, n, rows, self),
            }
            .filter(|v| v.is_finite())
            .map(|v| {
                if id != Volatility {
                    return v;
                }
                let periods: f64 = match interval {
                    Interval::Day => 252.,
                    Interval::Week => 52.,
                    Interval::Month => 12.,
                };
                v * (periods / 252.).sqrt()
            });
            if !main {
                let reading = if id == Breakout {
                    value.and_then(|v| percent(self.price, v))
                } else {
                    value
                };
                self.instances.insert(rule.field(id), reading);
                continue;
            }
            match id {
                Rsi => self.rsi = value,
                Atr => self.atr = value,
                AverageVolume => self.average = value,
                Relative => self.relative = value,
                Range => self.range5 = value,
                Breakout => self.prior_high_20 = value,
                _ => {
                    if let Some(v) = value {
                        self.additional.insert(id, v);
                    } else {
                        self.additional.remove(&id);
                    }
                }
            }
        }
    }
    fn configured(
        rows: &[Kline],
        months: i64,
        high_months: i64,
        period: impl Fn(Metric) -> usize,
    ) -> Option<Self> {
        let (bar, prior) = rows.split_last()?;
        if !(1..=12).contains(&months)
            || !rows.iter().all(valid)
            || !rows
                .windows(2)
                .all(|p| bar_day(p[0].open_time) < bar_day(p[1].open_time))
        {
            return None;
        }
        let price = bar.close;
        let previous = prior.last().map(|r| r.close);
        let day = bar_day(bar.open_time);
        let cutoff = months_ago(day, months);
        let first = rows.partition_point(|r| bar_day(r.open_time) <= cutoff);
        let reference = rows[..first]
            .last()
            .filter(|row| cutoff - bar_day(row.open_time) <= 7);
        let peak = if high_months == months {
            reference.and_then(|_| high(&rows[first..]))
        } else {
            let limit = months_ago(day, high_months);
            let end = rows.partition_point(|r| bar_day(r.open_time) <= limit);
            rows[..end]
                .last()
                .filter(|row| limit - bar_day(row.open_time) <= 7)
                .and_then(|_| high(&rows[end..]))
        };
        let ma = |r: &[Kline], n| average(r, n, |b| b.close);
        let range5 = tail(rows, period(Metric::Range))
            .and_then(|r| percent(high(r)?, r.iter().map(|v| v.low).reduce(f64::min)?));
        Some(Self {
            additional: BTreeMap::new(),
            instances: BTreeMap::new(),
            performance: Performance::from_daily(rows),
            averages: super::MovingAverages::from_daily(rows)?,
            trend: tail(rows, 30).map(|slice| std::array::from_fn(|i| slice[i].close)),
            price,
            day,
            previous,
            volume: bar.volume,
            change: previous.and_then(|v| percent(price, v)),
            gap: previous.and_then(|v| percent(bar.open, v)),
            gain: reference.and_then(|v| percent(price, v.close)),
            below_high: peak.and_then(|v| percent(price, v)).map(|v| -v),
            adr: average(rows, period(Metric::Adr), |r| {
                (r.high - r.low) * 100.0 / r.low
            }),
            atr: atr(rows, period(Metric::Atr)),
            rsi: rsi(rows, period(Metric::Rsi)),
            average: average(prior, period(Metric::AverageVolume), |r| r.volume),
            relative: average(prior, period(Metric::Relative), |r| r.volume)
                .filter(|&v| v > 0.0)
                .map(|v| bar.volume / v),
            prior_high_20: tail(prior, period(Metric::Breakout)).and_then(high),
            ma20: ma(rows, 20),
            ma20_past: rows.len().checked_sub(5).and_then(|n| ma(&rows[..n], 20)),
            ma50: ma(rows, 50),
            range5,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Extended {
    pub day: Option<i64>,
    pub pre_volume: Option<f64>,
    pub post_volume: Option<f64>,
    pub pre_change: Option<f64>,
    pub relative_at_time: Option<f64>,
}

impl Extended {
    /// Compare cumulative regular volume through the same completed interval on ten
    /// earlier session dates. On a half day the close follows the exchange calendar.
    pub fn calculate(rows: &[Kline], metrics: &Metrics, now: i64) -> Self {
        let Some(last) = rows.iter().rev().find(|r| r.open_time <= now && valid(r)) else {
            return Self::default();
        };
        let day = local_day(last.open_time);
        if day < metrics.day || !is_trading_day(day) {
            return Self::default();
        }
        let baseline = if day == metrics.day {
            metrics.previous
        } else {
            Some(metrics.price)
        };
        let mut result = Self {
            day: Some(day),
            ..Self::default()
        };
        let elapsed = (now - open_ms(day)).clamp(0, close_ms(day) - open_ms(day));
        let mut volumes = BTreeMap::<i64, f64>::new();
        let mut regular_starts = std::collections::BTreeSet::new();
        for bar in rows.iter().filter(|r| r.open_time <= now && valid(r)) {
            let t = bar.open_time;
            let date = local_day(t);
            let start = open_ms(date);
            if date == day && (midnight_ms(day) + PRE_MARKET_MS..start).contains(&t) {
                *result.pre_volume.get_or_insert(0.0) += bar.volume;
                result.pre_change = baseline.and_then(|v| percent(bar.close, v));
            } else if date == day && (close_ms(day)..midnight_ms(day) + NIGHT_MS).contains(&t) {
                *result.post_volume.get_or_insert(0.0) += bar.volume;
            } else if is_trading_day(date)
                && t >= start
                && t < close_ms(date)
                && close_ms(date) - start >= elapsed
                && bar.close_time < start + elapsed
            {
                if t == start {
                    regular_starts.insert(date);
                }
                *volumes.entry(date).or_default() += bar.volume;
            }
        }
        volumes.retain(|d, _| regular_starts.contains(d));
        if let Some(today) = volumes.remove(&day)
            && volumes.len() >= 10
        {
            let usual = volumes.values().rev().take(10).sum::<f64>() / 10.0;
            result.relative_at_time = (usual > 0.0).then(|| today / usual);
        }
        result
    }
}
