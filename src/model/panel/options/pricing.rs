use super::*;
use local_charts_market_core::market::option_price::{self, RISK_FREE_RATE};

const FRESH_MS: i64 = 5_000;

/// The time of the individual tick. A size or last trade never changes a bid's timestamp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Figure {
    pub value: f64,
    pub at_ms: i64,
    pub estimated: bool,
}

impl Figure {
    pub fn received(value: f64, at_ms: i64) -> Option<Self> {
        (value.is_finite() && value.abs() < f64::MAX && at_ms > 0).then_some(Self {
            value,
            at_ms,
            estimated: false,
        })
    }

    pub fn price(value: f64, at_ms: i64) -> Option<Self> {
        Self::received(value, at_ms).filter(|v| v.value > 0.)
    }

    pub(super) fn combine(self, other: Self, value: f64) -> Option<Self> {
        let mut result = Self::received(value, self.at_ms.min(other.at_ms))?;
        result.estimated = self.estimated || other.estimated;
        Some(result)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Feed {
    #[default]
    Unknown,
    Live,
    Frozen,
    Delayed,
    DelayedFrozen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    Bid,
    Ask,
    Delta,
    Iv,
    Volume,
    Gamma,
    TimeValue,
    OpenInterest,
    Last,
    Theta,
    Vega,
    Change,
    BreakEven,
    Time,
    Close,
}

impl Column {
    pub const ALL: [Self; 14] = [
        Self::Bid,
        Self::Ask,
        Self::Delta,
        Self::Iv,
        Self::Volume,
        Self::Gamma,
        Self::TimeValue,
        Self::OpenInterest,
        Self::Last,
        Self::Theta,
        Self::Vega,
        Self::Change,
        Self::BreakEven,
        Self::Time,
    ];
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Figures([Option<Figure>; Column::Close as usize + 1]);

impl std::ops::Index<Column> for Figures {
    type Output = Option<Figure>;
    fn index(&self, column: Column) -> &Self::Output {
        &self.0[column as usize]
    }
}

impl std::ops::IndexMut<Column> for Figures {
    fn index_mut(&mut self, column: Column) -> &mut Self::Output {
        &mut self.0[column as usize]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub contract: Arc<Contract>,
    pub generation: u64,
    pub active: bool,
    pub feed: Feed,
    /// Last confirmed read of the whole live line, independent of price changes.
    pub(crate) drained_ms: Option<i64>,
    pub data: Figures,
    /// Once a model tick arrives, its missing fields mean unavailable. A
    /// local estimate must never replace a value IBKR expressly withdrew.
    pub model_ms: Option<i64>,
    /// IBKR supplies this in currency units, including for magnified contracts.
    pub model_spot: Option<Figure>,
    /// The subscription is live but only some requested fields were granted.
    pub partial_subscription: bool,
}

impl Quote {
    pub fn new(contract: Arc<Contract>, generation: u64) -> Self {
        Self {
            contract,
            generation,
            active: true,
            feed: Feed::Unknown,
            drained_ms: None,
            data: Figures::default(),
            model_ms: None,
            model_spot: None,
            partial_subscription: false,
        }
    }

    /// A reader returning after a stall can have old ticks queued. Wait
    /// for the next timely drain before extending their validity.
    pub(crate) fn drained(&mut self, previous: i64, now_ms: i64) {
        self.drained_ms = Some(if now_ms.saturating_sub(previous) > FRESH_MS {
            previous
        } else {
            now_ms
        });
    }

    pub fn prices_current(&self, now_ms: i64) -> bool {
        [Column::Bid, Column::Ask].into_iter().all(|col| {
            self.data[col].is_some_and(|price| {
                let at = self.drained_ms.unwrap_or(price.at_ms);
                price.at_ms > 0
                    && price.at_ms <= at
                    && (0..=FRESH_MS).contains(&now_ms.saturating_sub(at))
            })
        })
    }

    pub fn mid(&self) -> Option<Figure> {
        let (bid, ask) = (self.data[Column::Bid]?, self.data[Column::Ask]?);
        let value = option_price::mid_price(Some(bid.value), Some(ask.value))?;
        bid.combine(ask, value)
    }

    /// Keep model ticks as reported. European estimates fill gaps for stocks
    /// and indices only, never Black-Scholes on a futures option.
    pub fn figures(&self, spot: Option<Figure>) -> Figures {
        use Column::*;
        let mut data = self.data;
        if let (Some(last), Some(close)) = (data[Last], data[Close])
            && close.value > 0.
        {
            data[Change] = last.combine(close, 100. * (last.value / close.value - 1.));
        }
        let c = &self.contract;
        let mid = self.mid();
        // This is the older side of the displayed book, never the last
        // unrelated tick. A lone price can still be labelled with its time.
        let time = match (data[Bid], data[Ask]) {
            (Some(bid), Some(ask)) => Some(bid.at_ms.min(ask.at_ms)),
            (bid, ask) => bid.or(ask).or(data[Last]).map(|v| v.at_ms),
        };
        if let Some(time) = time {
            data[Time] = Figure::received(time as f64, time);
        }
        if let Some(mid) = mid
            && let Some(value) = math::break_even(c.right, c.strike, mid.value)
        {
            data[BreakEven] = Some(Figure { value, ..mid });
        }
        let Some(spot) = spot else { return data };
        if let Some(mid) = mid {
            data[TimeValue] = mid.combine(
                spot,
                mid.value - math::intrinsic(c.right, spot.value, c.strike),
            );
        }
        if self.model_ms.is_some()
            || matches!(c.expiry.series.underlying.asset, Asset::Future { .. })
            || [Iv, Delta, Gamma, Theta, Vega]
                .into_iter()
                .all(|col| data[col].is_some())
        {
            return data;
        }
        let Some(input) = data[Iv].or(mid) else {
            return data;
        };
        let at_ms = input.at_ms.min(spot.at_ms);
        if !(0..=2_932_896).contains(&c.expiry.day) || at_ms <= 0 {
            return data;
        }
        let model = math::Model {
            spot: spot.value,
            strike: c.strike,
            right: c.right,
            rate: RISK_FREE_RATE,
            yield_rate: 0.,
            years: option_price::years_to_expiry(c.expiry.day, at_ms),
        };
        let estimate = |value| Figure {
            value,
            at_ms,
            estimated: true,
        };
        if data[Iv].is_none()
            && let Some(mid) = mid
        {
            data[Iv] = model.implied_volatility(mid.value).map(estimate);
        }
        if let Some(iv) = data[Iv]
            && let Some(g) = model.greeks(iv.value)
        {
            for (col, value) in [
                (Delta, g.delta),
                (Gamma, g.gamma),
                (Theta, g.theta),
                (Vega, g.vega),
            ] {
                data[col].get_or_insert_with(|| estimate(value));
            }
        }
        data
    }
}

impl Snapshot {
    /// The shared underlying line is supplied in the same currency units as
    /// the chain. A missing or impossible spot cannot drive ITM or selection.
    pub fn spot_price(&self) -> Option<Figure> {
        self.spot
            .filter(|f| f.at_ms <= self.now_ms && Figure::price(f.value, f.at_ms).is_some())
    }

    /// Only the nearest actual strike. Don't substitute a far OTM option just
    /// because its ticks arrived first, or request extra lines for an expiry chip.
    pub fn atm_iv(&self, expiry: &Expiry) -> Option<Figure> {
        if let Some((date, value)) = &self.retained_iv {
            return (date == expiry).then_some(*value).flatten();
        }
        let spot = self.spot_price()?;
        let chain = self.chain(expiry)?;
        let row = chain.rows.get(chain.nearest(Some(spot)))?;
        let mut iv = [Right::Call, Right::Put]
            .into_iter()
            .filter_map(|right| self.quote(row.contract(right)?)?.figures(Some(spot))[Column::Iv]);
        let a = iv.next()?;
        let mut value = if let Some(b) = iv.next() {
            a.combine(b, (a.value + b.value) * 0.5)?
        } else {
            a
        };
        value.estimated = true;
        value.at_ms = value.at_ms.min(spot.at_ms);
        Some(value)
    }
}
