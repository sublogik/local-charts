//! Twelve simple moving averages on US trading dates. A week starts on
//! Monday. An unfinished period ends at the most recent regular-session bar.
use crate::{Kline, calendar::civil_from_days, market::session::bar_day};

pub const PERIODS: [usize; 4] = [20, 50, 100, 200];
pub const ALL_MAS: u16 = (1 << 12) - 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovingAverages {
    pub day: i64,
    pub close: f64,
    /// Daily, weekly, monthly, each ordered by PERIODS.
    pub levels: [Option<f64>; 12],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distance {
    pub index: usize,
    pub level: f64,
    pub dollars: f64,
    pub percent: f64,
}

impl MovingAverages {
    /// Read the last close in each bucket, working backwards. A short history
    /// has no value for longer windows. Never fill them with shorter averages.
    pub fn from_daily(bars: &[Kline]) -> Option<Self> {
        let last = bars.last()?;
        let mut out = Self {
            day: bar_day(last.open_time),
            close: last.close,
            levels: [None; 12],
        };
        let mut sums = [0.0; 3];
        let mut counts = [0; 3];
        let mut previous = [i64::MAX; 3];
        for bar in bars.iter().rev() {
            let day = bar_day(bar.open_time);
            if day >= previous[0] || !bar.close.is_finite() || bar.close <= 0.0 {
                return None;
            }
            let (year, month, _) = civil_from_days(day);
            for (scale, key) in [day, (day + 3).div_euclid(7), year * 12 + month - 1]
                .into_iter()
                .enumerate()
            {
                if key == previous[scale] {
                    continue;
                }
                previous[scale] = key;
                if counts[scale] == 200 {
                    continue;
                }
                counts[scale] += 1;
                sums[scale] += bar.close;
                if let Some(slot) = PERIODS.iter().position(|&n| n == counts[scale]) {
                    let mean = sums[scale] / counts[scale] as f64;
                    out.levels[4 * scale + slot] = mean.is_finite().then_some(mean);
                }
            }
            if counts[2] == 200 {
                break;
            }
        }
        Some(out)
    }

    /// Replace the last price of the current day, week and month once. A
    /// later trading date needs a new sample and cannot use this adjustment.
    pub fn marked(mut self, day: i64, close: f64) -> Option<Self> {
        if self.day != day || close <= 0.0 || !close.is_finite() {
            return None;
        }
        for (i, level) in self.levels.iter_mut().enumerate() {
            if let Some(value) = level {
                *value += (close - self.close) / PERIODS[i % 4] as f64;
            }
        }
        self.close = close;
        Some(self)
    }

    pub fn distance(&self, index: usize) -> Option<Distance> {
        let level = (*self.levels.get(index)?)?;
        let dollars = self.close - level;
        let percent = 100.0 * dollars / level;
        (level > 0.0 && percent.is_finite()).then_some(Distance {
            index,
            level,
            dollars,
            percent,
        })
    }

    pub fn closest(&self, selected: u16, dollars: bool) -> Option<Distance> {
        let gap = |m: &Distance| {
            if dollars {
                m.dollars.abs()
            } else {
                m.percent.abs()
            }
        };
        (0..12)
            .filter(|i| selected & (1 << i) != 0)
            .filter_map(|i| self.distance(i))
            .min_by(|a, b| gap(a).total_cmp(&gap(b)).then(a.index.cmp(&b.index)))
    }
}
