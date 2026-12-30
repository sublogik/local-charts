//! Facts shared by the futures table, its market reader and the panel host.
//! No socket, wall clock, account name, order or drawing state lives here.
mod groups;
mod history;
mod hours;
mod quotes;

pub use groups::{Category, Group, Root};
pub use history::{DailyClose, History, HistoryKey};
pub use hours::{Hours, Session};
pub use quotes::{Feed, Quote, Reference, Sample, Spread, Trend};

use jiff::{Timestamp, ToSpan, civil::Date};
use local_charts_market_core::market::ibkr_listing::{Kind, Listing};
use std::sync::Arc;

/// The exchange units of the wire prices differ from the currency units of
/// minTick for e.g. grains. MBT and MET have fractional multipliers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Terms {
    pub multiplier: Option<f64>,
    min_tick: Option<f64>,
    pub magnifier: Option<i32>,
}

impl Terms {
    pub fn new(multiplier: Option<f64>, min_tick: f64, magnifier: i32) -> Self {
        Self {
            multiplier: multiplier.filter(|v| positive(*v)),
            min_tick: positive(min_tick).then_some(min_tick),
            magnifier: (magnifier > 0).then_some(magnifier),
        }
    }

    pub fn tick(self) -> Option<f64> {
        let tick = self.min_tick? * f64::from(self.magnifier?);
        positive(tick).then_some(tick)
    }

    pub fn tick_value(self) -> Option<f64> {
        let amount = self.min_tick? * self.multiplier?;
        positive(amount).then_some(amount)
    }

    pub fn notional(self, price: f64) -> Option<f64> {
        let amount = price * self.multiplier? / f64::from(self.magnifier?);
        (valid_price(price) && amount.is_finite()).then_some(amount)
    }
}

fn positive(value: f64) -> bool {
    valid_price(value) && value > 0.0
}

pub fn valid_price(value: f64) -> bool {
    value.is_finite() && value.abs() < f64::MAX
}

/// Always the dated listing. The delivery month is represented by its first
/// day, never computed from the last trading day (CL can expire a month early).
#[derive(Clone, Debug, PartialEq)]
pub struct Contract {
    pub root: Root,
    pub con_id: i32,
    pub local_symbol: Arc<str>,
    pub delivery: Date,
    pub last_trade: Option<Date>,
    pub expiration: Option<Date>,
    pub first_notice: Option<Date>,
    pub stops_ms: Option<i64>,
    pub terms: Terms,
    pub hours: Hours,
    /// Listing venue supplied by IBKR, independent of the requested route.
    pub listing: Option<Arc<str>>,
}

impl Contract {
    pub fn symbol(&self) -> Option<String> {
        Listing::id_for(
            Kind::Future,
            &self.local_symbol,
            self.root.exchange(),
            self.root.currency(),
            self.con_id,
        )
    }

    pub fn days_to_expiry(&self, now_ms: i64) -> Option<i32> {
        let today = self.hours.date(now_ms)?;
        Some(self.expiration?.since(today).ok()?.get_days())
    }

    fn last_day(&self) -> Option<Date> {
        self.last_trade.into_iter().chain(self.expiration).min()
    }

    pub fn expired(&self, now_ms: i64) -> bool {
        if self.stops_ms.is_some_and(|stop| now_ms >= stop) {
            return true;
        }
        self.hours
            .date(now_ms)
            .is_some_and(|day| self.last_day().is_some_and(|end| day > end))
    }

    /// Expiry alone cannot tell us when trading ends. Require the last
    /// trading date and, on that date, an unambiguous cutoff.
    pub fn active(&self, now_ms: i64) -> bool {
        let (Some(day), Some(last), Some(trading)) =
            (self.hours.date(now_ms), self.last_day(), self.last_trade)
        else {
            return false;
        };
        !self.expired(now_ms) && (day < last || (trading == last && self.stops_ms.is_some()))
    }

    /// This is a warning, never a command to switch the contract. Delivery
    /// risk can start before trading stops.
    pub fn roll_hint(&self, now_ms: i64) -> bool {
        let Some(deadline) = self.first_notice.into_iter().chain(self.last_day()).min() else {
            return false;
        };
        !self.expired(now_ms) && self.hours.near(now_ms, deadline)
    }

    pub(crate) fn eligible_history(&self, now_ms: i64) -> bool {
        let Some(today) = self.hours.date(now_ms) else {
            return false;
        };
        self.expiration
            .or(self.last_trade)
            .is_some_and(|end| today.checked_sub(2.years()).is_ok_and(|start| end >= start))
    }
}

/// One pair of contract-detail answers on one market connection. The host
/// replaces the whole chain on refresh, including the continuous mapping.
#[derive(Clone, Debug)]
pub struct Chain {
    pub root: Root,
    pub generation: u64,
    pub at_ms: i64,
    pub includes_expired: bool,
    months: Vec<Arc<Contract>>,
    front_index: Option<usize>,
}

impl Chain {
    pub fn new(
        root: Root,
        generation: u64,
        at_ms: i64,
        includes_expired: bool,
        mut months: Vec<Arc<Contract>>,
        continuous: Option<i32>,
    ) -> Self {
        // A repeated id with conflicting terms must not resolve to whichever
        // answer arrived first. Quarantine the whole conflicting group.
        months.sort_unstable_by_key(|m| m.con_id);
        let mut unique = Vec::with_capacity(months.len());
        for group in months.chunk_by(|a, b| a.con_id == b.con_id) {
            let month = &group[0];
            if month.root == root
                && month.con_id > 0
                && month.delivery.day() == 1
                && month.symbol().is_some()
                && group.iter().all(|m| m == month)
                && (!month.expired(at_ms) || (includes_expired && month.eligible_history(at_ms)))
            {
                unique.push(Arc::clone(month));
            }
        }
        unique.sort_unstable_by_key(|m| (m.delivery, m.last_trade, m.con_id));
        let front_index = continuous.and_then(|id| unique.iter().position(|m| m.con_id == id));
        Self {
            root,
            generation,
            at_ms,
            includes_expired,
            months: unique,
            front_index,
        }
    }

    pub fn months(&self) -> &[Arc<Contract>] {
        &self.months
    }

    pub fn front(&self, now_ms: i64) -> Option<&Arc<Contract>> {
        let m = &self.months[self.front_index?];
        (!m.expired(now_ms) && self.at_ms <= now_ms).then_some(m)
    }

    /// The next *later* delivery in the same product, even when IBKR has
    /// already rolled past a month that is still trading.
    pub fn next(&self, now_ms: i64) -> Option<&Arc<Contract>> {
        let front = self.front(now_ms)?;
        let mut later = self.months[self.front_index? + 1..]
            .iter()
            .filter(|m| front.can_spread_with(m, now_ms));
        let first = later.next()?;
        later
            .next()
            .is_none_or(|m| m.delivery != first.delivery)
            .then_some(first)
    }

    pub fn continuous_symbol(&self, now_ms: i64) -> Option<String> {
        Listing::id_for(
            Kind::ContinuousFuture,
            self.root.ib_symbol(),
            self.root.exchange(),
            self.root.currency(),
            self.front(now_ms)?.con_id,
        )
    }

    pub fn current(&self, generation: u64, now_ms: i64) -> bool {
        self.generation == generation
            && self.at_ms > 0
            && (0..900_000).contains(&now_ms.saturating_sub(self.at_ms))
            && Timestamp::from_millisecond(now_ms).is_ok()
    }
}

impl Contract {
    /// A calendar spread pairs two different deliveries in the same units.
    pub fn can_spread_with(&self, other: &Self, now_ms: i64) -> bool {
        self.delivery < other.delivery
            && self.compatible(other)
            && !self.expired(now_ms)
            && !other.expired(now_ms)
    }

    fn compatible(&self, other: &Self) -> bool {
        self.root == other.root
            && self.terms.multiplier.is_some()
            && self.terms.magnifier.is_some()
            && self.terms.multiplier == other.terms.multiplier
            && self.terms.magnifier == other.terms.magnifier
    }
}

#[cfg(test)]
mod tests;
