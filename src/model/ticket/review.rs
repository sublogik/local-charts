//! Facts a review may present. None is a permit to write. In particular the
//! reader can publish a refusal even when no OrderPlan exists.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExchangeRate {
    pub from: Text,
    pub to: Text,
    pub value: Number,
    pub at: Time,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Money {
    pub amount: Number,
    pub currency: Text,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Balances {
    pub identity: Option<Identity>,
    pub margin_conid: Option<i32>,
    pub at: Time,
    pub buying_power: Option<Number>,
    pub excess: Option<Number>,
    pub available: Option<Number>,
    pub futures_margin: Option<Timed<(Number, Number)>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margin {
    pub now: Option<Number>,
    pub change: Option<Number>,
    pub after: Option<Number>,
}

impl Margin {
    pub fn complete(self) -> bool {
        self.now.is_some() && self.change.is_some() && self.after.is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Impact {
    pub equity: Margin,
    pub initial: Margin,
    pub maintenance: Margin,
}

impl Impact {
    pub fn complete(self) -> bool {
        self.equity.complete() && self.initial.complete() && self.maintenance.complete()
    }

    pub fn available(self, securities: bool) -> Margin {
        if !securities {
            return Margin::default();
        }
        let diff = |a: Option<Number>, b: Option<Number>| a?.checked_sub(b?);
        Margin {
            now: diff(self.equity.now, self.initial.now),
            change: diff(self.equity.change, self.initial.change),
            after: diff(self.equity.after, self.initial.after),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Accepted,
    Refused { code: i32, reason: Text },
    WarningOnly(Text),
    Incomplete,
    Waiting,
}

/// A read-only projection. The dispatcher retains ownership of the non-cloneable
/// plan. The plan id is globally unique, including across windows and restarts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub id: u128,
    pub request: Arc<Request>,
    pub requested: Time,
    pub arrived: Time,
    pub decision: Decision,
    pub regular: Impact,
    pub extended: Option<Impact>,
    pub currency: Text,
    pub commission: Option<Money>,
    pub rate: Option<ExchangeRate>,
    pub warnings: Arc<[Text]>,
    pub layout: Layout,
    /// The dispatcher's calculation, checked against the editor before display.
    pub maximum_gap: u32,
}

impl Preview {
    pub fn check(&self, s: &Snapshot, expected: &Request) -> Result<(), Issue> {
        let r = &self.request;
        if r.as_ref() != expected {
            return Err(Issue::Changed);
        }
        match self.decision {
            Decision::Accepted => (),
            Decision::Refused { .. } => return Err(Issue::Refused),
            _ => return Err(Issue::Incomplete),
        }
        if self.id == 0
            || self.requested <= 0
            || self.requested > self.arrived
            || !fresh(self.arrived, s.now, 60_000)
        {
            return Err(Issue::Stale);
        }
        r.current(s)?;
        if (r.entry.is_none() || r.sale())
            && (s.book.complete_at < self.arrived || s.book.position.at < self.arrived)
        {
            return Err(Issue::Position);
        }
        if self.currency != r.identity.account.currency
            || !self.regular.complete()
            || self.extended.is_some_and(|v| !v.complete())
            || (r.session != Session::Regular && self.extended.is_none())
            || self
                .commission
                .as_ref()
                .is_some_and(|c| c.currency.trim().is_empty())
            || self.rate.as_ref().is_some_and(|fx| {
                fx.value <= Number::ZERO
                    || fx.at <= 0
                    || fx.at > self.arrived
                    || fx.from != r.market.contract.currency
                    || fx.to != self.currency
            })
            || self.maximum_gap != r.exits.gap()
            || r.layout != self.layout
        {
            return Err(Issue::Incomplete);
        }
        Ok(())
    }

    pub fn total(&self) -> Option<Number> {
        let amount = self.request.notional;
        let commission = self.commission.as_ref()?;
        if commission.currency != self.request.market.contract.currency
            || self.request.entry.is_none()
        {
            return None;
        }
        match self.request.side {
            Side::Buy => amount.checked_add(commission.amount),
            Side::Sell => amount.checked_sub(commission.amount),
        }
    }
}

impl Request {
    /// Reuse the allocation only while all facts that produced it still hold.
    /// Used by the form, the wait for a reply, and the confirmation itself.
    pub fn current(&self, s: &Snapshot) -> Result<(), Issue> {
        let r = self;
        s.writable(r.entry.is_none() || r.sale())?;
        if r.period != s.book.period
            || r.identity != s.book.identity
            || r.unconfirmed != s.book.unconfirmed
            || r.market != s.market
            || r.revision != s.book.revision
            || r.held != s.book.position.held
            || (r.entry.is_none() && Some(r.reference) != s.book.position.average)
            || r.orders != s.book.orders
            || r.reserved != s.book.position.reserved
            || r.protected != s.book.position.protected
            || r.gap_limit != s.gap_limit
        {
            return Err(Issue::Changed);
        }
        if s.market.window(r.session, s.now).ok() != Some(r.window)
            || matches!(r.tif, Tif::Gtd(end) if end <= s.now)
            || (!r.exits.coverage.slices.is_empty()
                && matches!(r.exits.tif, Tif::Gtd(end) if end <= s.now))
        {
            return Err(Issue::Expired);
        }
        if let Some((bid, ask, seen)) = r.quick
            && (s.synthetic || !fresh(seen, s.now, 10_000) || (bid, ask) != s.bbo()?)
        {
            return Err(Issue::Moved);
        }
        if let Some(t) = r.entry {
            if t.limit.is_none()
                && let Some(c) = &r.conversion
                && s.bbo()?.1 != c.price
            {
                return Err(Issue::Moved);
            }
            if t.price().is_none() {
                let (bid, ask) = s.bbo()?;
                let mark = if r.side == Side::Buy || r.conversion.is_some() {
                    ask
                } else {
                    bid
                };
                if mark != r.reference {
                    return Err(Issue::Moved);
                }
            }
        } else {
            let (bid, ask) = s.bbo()?;
            let long = r.side == Side::Buy;
            let market = if long { bid } else { ask };
            for (levels, target) in [(&r.exits.stops, false), (&r.exits.targets, true)] {
                if levels.iter().any(|t| {
                    t.price()
                        .is_none_or(|p| p == market || (p > market) != (target == long))
                }) {
                    return Err(Issue::Moved);
                }
            }
        }
        Ok(())
    }

    pub fn sale(&self) -> bool {
        self.entry.is_some()
            && self.held.abs() >= Number::from(self.quantity)
            && (self.held > Number::ZERO) == (self.side == Side::Sell)
    }

    pub fn short(&self) -> bool {
        self.entry.is_some() && self.side == Side::Sell && !self.sale()
    }

    /// Entry or sale if filled, excluding attached exits. For a holding with
    /// no entry, count a paired target and stop once, even with partial cover.
    pub fn position_if_filled(&self) -> Margin {
        let (side, qty) = if self.entry.is_some() {
            (self.side, self.quantity)
        } else {
            let covered = self.exits.coverage.slices.iter().map(|s| s.quantity).sum();
            (self.side.opposite(), covered)
        };
        let change = match side {
            Side::Buy => Number::from(qty),
            Side::Sell => -Number::from(qty),
        };
        Margin {
            now: Some(self.held),
            change: Some(change),
            after: self.held.checked_add(change),
        }
    }

    /// Sum each logical exit once. A master or a second member of the
    /// same pair must not appear in both sides of this estimate.
    pub fn reward_risk(&self) -> Option<(Number, Number)> {
        if self.exits.method == Method::Alerts
            || self.exits.targets.is_empty()
            || self.exits.stops.is_empty()
        {
            return None;
        }
        let sum = |levels: &[Terms], sizes: &[u32]| {
            levels
                .iter()
                .zip(sizes)
                .try_fold(Number::ZERO, |total, (level, qty)| {
                    total.checked_add(self.estimate(level.price()?, *qty)?)
                })
        };
        let gain = sum(&self.exits.targets, &self.exits.coverage.targets)?;
        let loss = sum(&self.exits.stops, &self.exits.coverage.stops)?;
        Some((gain, loss))
    }

    pub fn estimate(&self, price: Number, quantity: u32) -> Option<Number> {
        let delta = match self.side {
            Side::Buy => price.checked_sub(self.reference)?,
            Side::Sell => self.reference.checked_sub(price)?,
        };
        self.market.contract.value(delta, quantity)
    }
}
