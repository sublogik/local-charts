use super::{Contract, valid_price};
use jiff::civil::Date;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample<T> {
    pub value: T,
    /// Milliseconds UTC. A price uses its exchange time when available.
    /// A field without an exchange clock keeps its own receipt time.
    pub at_ms: i64,
}

impl<T> Sample<T> {
    pub fn new(value: T, at_ms: i64) -> Self {
        Self { value, at_ms }
    }

    pub fn known(&self, now_ms: i64) -> bool {
        self.at_ms > 0 && self.at_ms <= now_ms
    }

    pub fn fresh(&self, now_ms: i64) -> bool {
        self.known(now_ms) && now_ms - self.at_ms <= 30_000
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Feed {
    #[default]
    Unknown,
    Live,
    Delayed,
    Frozen,
    DelayedFrozen,
}

/// IBKR streams the previous close without a final-settlement flag. Keep
/// this distinction visible even where the two numbers normally coincide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reference {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Only an identified settlement can supply this reference"
        )
    )]
    Settlement(f64),
    PreviousClose(f64),
}

impl Reference {
    pub fn value(self) -> f64 {
        match self {
            Self::Settlement(v) | Self::PreviousClose(v) => v,
        }
    }
}

/// A bounded series, shared by the pinned row, the month and the sleep copy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trend(Arc<[Sample<f64>]>);

impl Trend {
    pub const MAX: usize = 32;

    pub fn new(mut points: Vec<Sample<f64>>) -> Self {
        points.retain(|p| p.at_ms > 0 && valid_price(p.value));
        points.sort_by_key(|p| p.at_ms);
        // Later corrections at the same time replace the first reading.
        points.dedup_by(|new, old| {
            if new.at_ms != old.at_ms {
                return false;
            }
            *old = *new;
            true
        });
        points.drain(..points.len().saturating_sub(Self::MAX));
        Self(points.into())
    }

    pub fn points(&self) -> &[Sample<f64>] {
        &self.0
    }

    pub fn through(&self, now_ms: i64) -> &[Sample<f64>] {
        &self.0[..self.0.partition_point(|p| p.at_ms <= now_ms)]
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quote {
    pub feed: Feed,
    pub last: Option<Sample<f64>>,
    pub trade_time_known: bool,
    pub bid: Option<Sample<f64>>,
    pub ask: Option<Sample<f64>>,
    pub volume: Option<Sample<u64>>,
    pub open_interest: Option<Sample<u64>>,
    /// The date is the trading day *for which* the reference is valid.
    pub reference: Option<Sample<(Date, Reference)>>,
    pub trend: Trend,
}

impl Quote {
    pub fn last_at(&self, now_ms: i64) -> Option<Sample<f64>> {
        self.last
            .filter(|p| p.known(now_ms) && valid_price(p.value))
    }

    pub fn sides(&self, now_ms: i64) -> (Option<Sample<f64>>, Option<Sample<f64>>) {
        let side = |s: &Sample<f64>| s.known(now_ms) && valid_price(s.value);
        let (bid, ask) = (self.bid.filter(side), self.ask.filter(side));
        if matches!((bid, ask), (Some(b), Some(a)) if b.value > a.value) {
            (None, None)
        } else {
            (bid, ask)
        }
    }

    /// Volume accumulates over an exchange session, including overnight.
    /// Unlike open interest, a prior session's total isn't today's figure.
    pub fn volume_at(&self, contract: &Contract, now_ms: i64) -> Option<Sample<u64>> {
        let volume = self.volume.filter(|v| v.known(now_ms))?;
        let day = |ms| {
            contract
                .hours
                .display_day(ms)
                .or_else(|| contract.hours.date(ms))
        };
        (day(volume.at_ms)? == day(now_ms)?).then_some(volume)
    }

    pub fn change(&self, contract: &Contract, now_ms: i64) -> Option<(Reference, f64)> {
        let price = self.last_at(now_ms)?;
        let Sample {
            value: (day, basis),
            ..
        } = self.reference.filter(|r| r.known(now_ms))?;
        // A newly opened line can replay the previous session's last trade.
        // Don't price that against the new day's settlement.
        if !self.trade_time_known
            || contract.hours.trading_day(price.at_ms)? != day
            || contract.hours.display_day(now_ms)? != day
        {
            return None;
        }
        let reference = basis.value();
        if !valid_price(reference) || reference == 0.0 {
            return None;
        }
        let pct = (price.value - reference) / reference.abs() * 100.0;
        pct.is_finite().then_some((basis, pct))
    }
}

/// Indicative near minus far, never a combo quote. The oldest leg dates the
/// spread. Don't make a synthetic market out of a delayed and a live leg.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub last: Option<Sample<f64>>,
    pub bid: Option<Sample<f64>>,
    pub ask: Option<Sample<f64>>,
}

impl Spread {
    pub fn between(
        near: (&Contract, &Quote),
        far: (&Contract, &Quote),
        now_ms: i64,
    ) -> Option<Self> {
        let ((n, a), (f, b)) = (near, far);
        if n.con_id == f.con_id
            || n.delivery >= f.delivery
            || !n.compatible(f)
            || !n.active(now_ms)
            || !f.active(now_ms)
            || a.feed != b.feed
            || !matches!(a.feed, Feed::Live | Feed::Delayed)
        {
            return None;
        }
        let difference = |x: Option<Sample<f64>>, y: Option<Sample<f64>>, trade: bool| {
            let (x, y) = (x?, y?);
            let ms = x.at_ms.min(y.at_ms);
            // Only delayed trades have a delayed exchange timestamp. The
            // two sides are stamped on receipt even for a delayed line.
            let fresh = if trade && a.feed == Feed::Delayed {
                x.known(now_ms) && y.known(now_ms) && now_ms.saturating_sub(ms) <= 1_800_000
            } else {
                x.fresh(now_ms) && y.fresh(now_ms)
            };
            let value = x.value - y.value;
            (fresh && x.at_ms.abs_diff(y.at_ms) <= 5_000 && valid_price(value))
                .then_some(Sample::new(value, ms))
        };
        let (ab, aa) = a.sides(now_ms);
        let (bb, ba) = b.sides(now_ms);
        let last = if a.trade_time_known && b.trade_time_known {
            difference(a.last_at(now_ms), b.last_at(now_ms), true)
        } else {
            None
        };
        let bid = difference(ab, ba, false);
        let ask = difference(aa, bb, false);
        (last.is_some() || bid.is_some() || ask.is_some()).then_some(Self { last, bid, ask })
    }
}
