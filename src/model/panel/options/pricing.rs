use super::*;
use local_charts_market_core::market::option_price::{self, RISK_FREE_RATE};
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Bid,
    Ask,
    Mid,
    Last,
    Spread,
    Delta,
    Iv,
    Volume,
    Gamma,
    TimeValue,
    OpenInterest,
    VolOi,
    Theta,
    Vega,
    Intrinsic,
    Pop,
    Change,
    BreakEven,
    Time,
    Close,
}

impl Column {
    /// Original 14 columns used in Broker mode.
    pub const BROKER_ALL: [Self; 14] = [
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

    pub const ALL: [Self; 19] = [
        Self::Bid,
        Self::Ask,
        Self::Mid,
        Self::Last,
        Self::Spread,
        Self::Delta,
        Self::Iv,
        Self::Volume,
        Self::Gamma,
        Self::TimeValue,
        Self::OpenInterest,
        Self::VolOi,
        Self::Theta,
        Self::Vega,
        Self::Intrinsic,
        Self::Pop,
        Self::Change,
        Self::BreakEven,
        Self::Time,
    ];
}

/// Curated column presets offered in the Option Chain header's Columns menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnPreset {
    Standard,
    Greeks,
    Income,
    Liquidity,
}

impl ColumnPreset {
    pub const ALL: [Self; 4] = [
        Self::Standard,
        Self::Greeks,
        Self::Income,
        Self::Liquidity,
    ];

    pub fn columns(self) -> &'static [Column] {
        use Column::*;
        match self {
            Self::Standard => &[Bid, Ask, Last, Iv, Delta, Volume, OpenInterest],
            Self::Greeks => &[Bid, Ask, Iv, Delta, Gamma, Theta, Vega],
            Self::Income => &[Bid, Ask, Spread, TimeValue, Delta, Theta, Pop, OpenInterest],
            Self::Liquidity => &[Bid, Ask, Mid, Spread, Volume, OpenInterest, VolOi],
        }
    }
}

/// Put/Call summary ratios across all strikes of the active expiration.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChainRatios {
    pub put_call_oi: Option<f64>,
    pub put_call_vol: Option<f64>,
}

/// Market-implied 1-sigma expected move for an expiration (`±$ / ±%`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpectedMove {
    pub dollars: f64,
    pub percent: f64,
    pub estimated: bool,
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
        if let Some(mid) = mid {
            data[Mid] = Some(mid);
        }
        if let (Some(bid), Some(ask)) = (data[Bid], data[Ask])
            && ask.value >= bid.value
        {
            data[Spread] = bid.combine(ask, ask.value - bid.value);
        }
        if let (Some(vol), Some(oi)) = (data[Volume], data[OpenInterest])
            && oi.value > 0.0
        {
            data[VolOi] = vol.combine(oi, vol.value / oi.value);
        }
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
        if let Some(spot) = spot {
            let intr = math::intrinsic(c.right, spot.value, c.strike);
            data[Intrinsic] = Figure::received(intr, spot.at_ms).map(|mut f| {
                f.estimated = spot.estimated;
                f
            });
            if let Some(mid) = mid {
                data[TimeValue] = mid.combine(spot, (mid.value - intr).max(0.0));
            }
            let can_estimate = self.model_ms.is_none()
                && !matches!(c.expiry.series.underlying.asset, Asset::Future { .. })
                && ![Iv, Delta, Gamma, Theta, Vega]
                    .into_iter()
                    .all(|col| data[col].is_some());
            if can_estimate
                && let Some(input) = data[Iv].or(mid)
            {
                let at_ms = input.at_ms.min(spot.at_ms);
                if (0..=2_932_896).contains(&c.expiry.day) && at_ms > 0 {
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
                }
            }
        }
        // Estimated OTM / credit-seller probability of profit: 1 - |Delta|.
        if let Some(delta) = data[Delta] {
            let pop = (1.0 - delta.value.abs()).clamp(0.0, 1.0);
            data[Pop] = Some(Figure {
                value: pop,
                at_ms: delta.at_ms,
                estimated: true,
            });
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

    /// Put/Call open interest and volume ratios across all strikes in `expiry`.
    pub fn ratios(&self, expiry: &Expiry) -> ChainRatios {
        let Some(chain) = self.chain(expiry) else {
            return ChainRatios::default();
        };
        let (mut call_oi, mut put_oi, mut call_vol, mut put_vol) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        for row in &chain.rows {
            if let Some(c) = &row.call
                && let Some(q) = self.quote(c)
            {
                if let Some(oi) = q.data[Column::OpenInterest] {
                    call_oi += oi.value.max(0.0);
                }
                if let Some(vol) = q.data[Column::Volume] {
                    call_vol += vol.value.max(0.0);
                }
            }
            if let Some(p) = &row.put
                && let Some(q) = self.quote(p)
            {
                if let Some(oi) = q.data[Column::OpenInterest] {
                    put_oi += oi.value.max(0.0);
                }
                if let Some(vol) = q.data[Column::Volume] {
                    put_vol += vol.value.max(0.0);
                }
            }
        }
        ChainRatios {
            put_call_oi: (call_oi > 0.0 && put_oi > 0.0).then_some(put_oi / call_oi),
            put_call_vol: (call_vol > 0.0 && put_vol > 0.0).then_some(put_vol / call_vol),
        }
    }

    /// Implied expected move for `expiry`, computed from the ATM straddle
    /// (`0.85 * (ATM call + ATM put)`), or from ATM IV × sqrt(DTE/365) when one side is unquoted.
    pub fn expected_move(&self, expiry: &Expiry) -> Option<ExpectedMove> {
        let spot = self.spot_price()?;
        if spot.value <= 0.0 {
            return None;
        }
        let chain = self.chain(expiry)?;
        let row = chain.rows.get(chain.nearest(Some(spot)))?;
        let leg_price = |right: Right| -> Option<f64> {
            let q = self.quote(row.contract(right)?)?;
            q.mid()
                .or(q.data[Column::Last])
                .map(|f| f.value)
                .filter(|v| v.is_finite() && *v > 0.0)
        };
        if let (Some(call_p), Some(put_p)) = (leg_price(Right::Call), leg_price(Right::Put)) {
            let dollars = 0.85 * (call_p + put_p);
            let percent = (dollars / spot.value) * 100.0;
            if dollars.is_finite() && percent.is_finite() && dollars > 0.0 {
                return Some(ExpectedMove {
                    dollars,
                    percent,
                    estimated: true,
                });
            }
        }
        let iv = self.atm_iv(expiry)?;
        let days = (expiry.day - self.today).max(1) as f64;
        let dollars = spot.value * iv.value * (days / 365.0).sqrt();
        let percent = (dollars / spot.value) * 100.0;
        (dollars.is_finite() && percent.is_finite() && dollars > 0.0).then_some(ExpectedMove {
            dollars,
            percent,
            estimated: true,
        })
    }

    /// Max Pain strike for `expiry`: the strike `K` that minimizes total intrinsic payout
    /// across all listed calls and puts weighted by open interest.
    pub fn max_pain(&self, expiry: &Expiry) -> Option<f64> {
        let chain = self.chain(expiry)?;
        if chain.rows.is_empty() {
            return None;
        }
        let strikes: Vec<(f64, f64, f64)> = chain
            .rows
            .iter()
            .map(|row| {
                let call_oi = row
                    .call
                    .as_ref()
                    .and_then(|c| self.quote(c))
                    .and_then(|q| q.data[Column::OpenInterest])
                    .map_or(0.0, |f| f.value.max(0.0));
                let put_oi = row
                    .put
                    .as_ref()
                    .and_then(|p| self.quote(p))
                    .and_then(|q| q.data[Column::OpenInterest])
                    .map_or(0.0, |f| f.value.max(0.0));
                (row.strike, call_oi, put_oi)
            })
            .collect();
        let total_oi: f64 = strikes.iter().map(|(_, c, p)| c + p).sum();
        if total_oi <= 0.0 {
            return None;
        }
        let mut best: Option<(f64, f64)> = None;
        for &(candidate, _, _) in &strikes {
            let payout: f64 = strikes
                .iter()
                .map(|&(k, call_oi, put_oi)| {
                    call_oi * (candidate - k).max(0.0) + put_oi * (k - candidate).max(0.0)
                })
                .sum();
            if best.is_none_or(|(_, min_p)| payout < min_p) {
                best = Some((candidate, payout));
            }
        }
        best.map(|(k, _)| k)
    }

    /// Peak open interest across all calls and puts in `expiry` (for OI strength bars).
    pub fn peak_open_interest(&self, expiry: &Expiry) -> f64 {
        let Some(chain) = self.chain(expiry) else {
            return 0.0;
        };
        chain
            .rows
            .iter()
            .flat_map(|r| r.call.iter().chain(&r.put))
            .filter_map(|c| self.quote(c)?.data[Column::OpenInterest])
            .map(|f| f.value.max(0.0))
            .fold(0.0_f64, f64::max)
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
