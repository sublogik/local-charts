//! What a trade or a completed OHLC bar can actually prove. A provider need
//! not say whether the high came before the low. Never invent that order.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Side {
    Up,
    Down,
}

impl Side {
    /// Touching a level from one side counts. Departing from it does not.
    pub fn between(previous: f64, before: f64, price: f64, level: f64) -> Option<Self> {
        if previous < before && price >= level {
            Some(Self::Up)
        } else if previous > before && price <= level {
            Some(Self::Down)
        } else {
            None
        }
    }
}

/// A saved copy of the geometry. The anchor times are absolute so panning a
/// chart, changing its interval or closing its tab cannot move an alert.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub start_ms: i64,
    pub start: f64,
    pub end_ms: i64,
    pub end: f64,
    pub offset: f64,
}

impl Line {
    pub fn at(self, time_ms: i64) -> Option<f64> {
        let span = i128::from(self.end_ms) - i128::from(self.start_ms);
        if span == 0 {
            return None;
        }
        let elapsed = i128::from(time_ms) - i128::from(self.start_ms);
        self.at_fraction(elapsed as f64 / span as f64)
    }

    /// The chart already mapped the two anchor times to trading slots.
    pub fn at_fraction(self, fraction: f64) -> Option<f64> {
        let value = self.start + (self.end - self.start) * fraction + self.offset;
        value.is_finite().then_some(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub start_ms: i64,
    pub end_ms: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub side: Side,
    /// A price known to have traded, never the threshold substituted for a trade.
    pub price: f64,
    pub level: f64,
}

impl Bar {
    pub fn complete(self, from: i64, through: i64) -> bool {
        self.start_ms >= from
            && self.start_ms <= self.end_ms
            && self.end_ms <= through
            && [self.open, self.high, self.low, self.close]
                .iter()
                .all(|p| p.is_finite())
            && self.low <= self.open.min(self.close)
            && self.high >= self.open.max(self.close)
    }

    /// There can be a gap to the open and a round trip inside the bar.
    /// Count only transitions forced in *both* possible orders of the wicks.
    /// For a moving line a wick must clear its most distant value in the bar.
    pub fn crossings(
        self,
        previous: Option<(f64, f64)>,
        start_level: f64,
        end_level: f64,
    ) -> impl Iterator<Item = Hit> {
        let opening = previous.and_then(|(price, old_level)| {
            Side::between(price, old_level, self.open, start_level).map(|side| Hit {
                side,
                price: self.open,
                level: start_level,
            })
        });
        let upper = start_level.max(end_level);
        let lower = start_level.min(end_level);
        let up = if self.open < start_level && self.high >= upper {
            Some(Hit {
                side: Side::Up,
                price: self.high,
                level: upper,
            })
        } else if (self.open < start_level || self.low < lower) && self.close >= end_level {
            Some(Hit {
                side: Side::Up,
                price: self.close,
                level: end_level,
            })
        } else {
            None
        };
        let down = if self.open > start_level && self.low <= lower {
            Some(Hit {
                side: Side::Down,
                price: self.low,
                level: lower,
            })
        } else if (self.open > start_level || self.high > upper) && self.close <= end_level {
            Some(Hit {
                side: Side::Down,
                price: self.close,
                level: end_level,
            })
        } else {
            None
        };
        let inside = if self.open > start_level {
            [down, up]
        } else {
            [up, down]
        };
        opening.into_iter().chain(inside.into_iter().flatten())
    }
}

/// A live crossing may have been anywhere after the previous observation.
/// Match it to *one* proof in the overlapping history. Keep these claims with
/// the rule across restarts and history clears, independent of delivery.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub after_ms: i64,
    pub at_ms: i64,
    pub side: Side,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    /// Last completed bar, independently of the newest live price.
    pub through_ms: Option<i64>,
    pub close: Option<f64>,
    pub claims: Vec<Claim>,
    pub last_fire_ms: Option<i64>,
    pub last_bar_ms: Option<i64>,
}

impl Progress {
    pub fn consume(&mut self, bar: Bar, side: Side) -> bool {
        if let Some(i) = self
            .claims
            .iter()
            .position(|c| c.side == side && c.at_ms >= bar.start_ms && c.after_ms < bar.end_ms)
        {
            self.claims.remove(i);
            true
        } else {
            false
        }
    }

    pub fn settle(&mut self, bar: Bar) {
        self.through_ms = Some(bar.end_ms);
        self.close = Some(bar.close);
        self.claims.retain(|c| c.at_ms > bar.end_ms);
    }

    pub fn due(&self, at_ms: i64, bar_ms: Option<i64>, pause_ms: i64) -> bool {
        bar_ms.is_none_or(|bar| self.last_bar_ms.is_none_or(|last| bar > last))
            && (pause_ms == 0
                || self
                    .last_fire_ms
                    .is_none_or(|last| at_ms.saturating_sub(last) >= pause_ms))
    }

    pub fn fired(&mut self, at_ms: i64, bar_ms: Option<i64>) {
        self.last_fire_ms = Some(self.last_fire_ms.map_or(at_ms, |last| last.max(at_ms)));
        if let Some(bar) = bar_ms {
            self.last_bar_ms = Some(bar);
        }
    }
}

#[cfg(test)]
mod tests;
