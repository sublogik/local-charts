use super::{Field, Filters, Interval, Metric, Preset, Rule};
use crate::Kline;
use crate::calendar::{civil_from_days, days_from_civil};
use crate::market::session::{
    NIGHT_MS, PRE_MARKET_MS, bar_day, close_ms, is_trading_day, local_day, local_instant, open_ms,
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

    pub fn anchors(&self) -> [Option<f64>; 7] {
        self.anchors
    }

    pub fn from_anchors(anchors: [Option<f64>; 7]) -> Self {
        Self { anchors }
    }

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

fn valid_prices(b: &Kline) -> bool {
    [b.open, b.high, b.low, b.close]
        .iter()
        .all(|v| v.is_finite())
        && b.low > 0.0
        && b.high >= b.low
        && (b.low..=b.high).contains(&b.close)
        && (b.low..=b.high).contains(&b.open)
}

fn valid_volume(volume: f64) -> bool {
    volume.is_finite() && volume >= 0.0
}

fn valid(b: &Kline) -> bool {
    valid_prices(b) && valid_volume(b.volume)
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
    /// Shared boundary between the initial broker sample and the deferred daily studies.
    pub const SHORT_DAILY_BARS: usize = 286;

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
        data.studies(rows, preset, filters, Interval::Day, false);
        data.longer_studies(rows, preset, filters);
        Some(data)
    }

    /// Merge older bars without re-seeding already qualified daily studies. The last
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
        self.studies(rows, preset, filters, Interval::Day, true);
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
                self.studies(&aggregate(rows, interval), preset, filters, interval, false);
            }
        }
    }

    fn studies(
        &mut self,
        rows: &[Kline],
        preset: Preset,
        filters: &Filters,
        interval: Interval,
        deferred_only: bool,
    ) {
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
            // The short pass already computed ordinary daily base metrics in
            // configured(). Deferred studies need the full sample for both the
            // primary rule and any additional lengths of the same metric.
            if deferred_only {
                if id.required_bars(rule.period) <= Self::SHORT_DAILY_BARS {
                    continue;
                }
            } else if main && !id.extra() && interval == Interval::Day {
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

const EXTENDED_STEP_MS: i64 = 900_000;

fn previous_trading_day(mut day: i64) -> i64 {
    day -= 1;
    while !is_trading_day(day) {
        day -= 1;
    }
    day
}

fn current_session_day(now: i64) -> i64 {
    let day = local_day(now);
    if is_trading_day(day) && now >= local_instant(day, PRE_MARKET_MS) {
        day
    } else {
        previous_trading_day(day)
    }
}

impl Extended {
    /// Compare cumulative regular volume through the same completed 15-minute slots on
    /// ten earlier session dates. On a half day the close follows the exchange calendar.
    pub fn calculate(rows: &[Kline], metrics: &Metrics, now: i64) -> Self {
        let day = current_session_day(now);
        if day < metrics.day {
            return Self::default();
        }
        let baseline = if day == metrics.day {
            metrics.previous
        } else if metrics.day == previous_trading_day(day) {
            Some(metrics.price)
        } else {
            None
        };
        let pre_start = local_instant(day, PRE_MARKET_MS);
        let reg_open = open_ms(day);
        let reg_close = close_ms(day);
        let post_end = local_instant(day, NIGHT_MS);
        let elapsed = (now - reg_open).clamp(0, reg_close - reg_open);
        let slots = usize::try_from(elapsed / EXTENDED_STEP_MS).unwrap_or(0);
        let window = i64::try_from(slots).unwrap_or(0) * EXTENDED_STEP_MS;

        let mut has_target_bar = false;
        let mut pre_volume: Option<f64> = None;
        let mut pre_volume_invalid = false;
        let mut last_pre: Option<(i64, f64)> = None;
        let mut post_volume: Option<f64> = None;
        let mut post_volume_invalid = false;
        let mut session_slots = BTreeMap::<i64, Vec<Option<f64>>>::new();

        for bar in rows
            .iter()
            .filter(|r| r.open_time <= now && valid_prices(r))
        {
            let t = bar.open_time;
            let date = local_day(t);
            if date > day {
                continue;
            }
            if date == day && (pre_start..post_end).contains(&t) {
                has_target_bar = true;
            }
            let start = open_ms(date);
            if date == day && (pre_start..reg_open).contains(&t) {
                if valid_volume(bar.volume) {
                    *pre_volume.get_or_insert(0.0) += bar.volume;
                } else {
                    pre_volume_invalid = true;
                }
                if last_pre.is_none_or(|(prev_t, _)| t >= prev_t) {
                    last_pre = Some((t, bar.close));
                }
            } else if date == day && (reg_close..post_end).contains(&t) {
                if valid_volume(bar.volume) {
                    *post_volume.get_or_insert(0.0) += bar.volume;
                } else {
                    post_volume_invalid = true;
                }
            } else if slots > 0
                && is_trading_day(date)
                && t >= start
                && t < close_ms(date)
                && close_ms(date) - start >= window
                && bar.close_time == t + EXTENDED_STEP_MS - 1
            {
                let offset = t - start;
                if offset % EXTENDED_STEP_MS == 0 {
                    let slot = (offset / EXTENDED_STEP_MS) as usize;
                    if slot < slots {
                        let entry = session_slots
                            .entry(date)
                            .or_insert_with(|| vec![None; slots]);
                        entry[slot] = valid_volume(bar.volume).then_some(bar.volume);
                    }
                }
            }
        }

        if !has_target_bar {
            return Self::default();
        }

        let mut result = Self {
            day: Some(day),
            pre_volume: (!pre_volume_invalid).then_some(pre_volume).flatten(),
            post_volume: (!post_volume_invalid).then_some(post_volume).flatten(),
            pre_change: last_pre.and_then(|(_, close)| baseline.and_then(|v| percent(close, v))),
            relative_at_time: None,
        };

        if slots > 0 {
            let mut complete = BTreeMap::<i64, f64>::new();
            for (date, bars) in session_slots {
                if bars.iter().all(Option::is_some) {
                    complete.insert(date, bars.into_iter().flatten().sum());
                }
            }
            if let Some(today) = complete.remove(&day)
                && complete.len() >= 10
            {
                let usual = complete.values().rev().take(10).sum::<f64>() / 10.0;
                result.relative_at_time = (usual > 0.0).then(|| today / usual);
            }
        }

        result
    }
}
