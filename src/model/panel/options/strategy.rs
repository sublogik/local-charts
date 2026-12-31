use super::*;
use math::{PayoffLeg, Spread, Strategy};

pub const MAX_LEGS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Leg {
    pub contract: Arc<Contract>,
    /// Positive buys, negative sells.
    pub quantity: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Basket(Vec<Leg>);

impl Basket {
    pub fn legs(&self) -> &[Leg] {
        &self.0
    }

    pub fn allows(&self, contract: &Contract, change: i32) -> bool {
        if change == 0 || change.unsigned_abs() > 999 {
            return false;
        }
        if let Some(leg) = self.0.iter().find(|leg| leg.contract.id == contract.id) {
            return leg.contract.as_ref() == contract
                && (leg.quantity + change).unsigned_abs() <= 999;
        }
        self.0.len() < MAX_LEGS
            && self
                .0
                .first()
                .is_none_or(|leg| leg.contract.expiry.series == contract.expiry.series)
    }

    /// Opposite clicks reduce a ratio instead of creating opposing orders.
    pub fn adjust(&mut self, contract: &Arc<Contract>, change: i32) -> bool {
        if !self.allows(contract, change) {
            return false;
        }
        if let Some(i) = self.0.iter().position(|leg| leg.contract.id == contract.id) {
            self.0[i].quantity += change;
            if self.0[i].quantity == 0 {
                self.0.remove(i);
            }
        } else {
            self.0.push(Leg {
                contract: contract.clone(),
                quantity: change,
            });
        }
        true
    }

    pub fn remove(&mut self, index: usize) {
        self.0.remove(index);
    }

    /// Flips Buy ↔ Sell on the leg at `index`.
    pub fn flip(&mut self, index: usize) {
        if let Some(leg) = self.0.get_mut(index) {
            leg.quantity = -leg.quantity;
        }
    }

    /// Flips Buy ↔ Sell across every leg in the basket.
    pub fn invert(&mut self) -> bool {
        if self.0.is_empty() {
            return false;
        }
        for leg in &mut self.0 {
            leg.quantity = -leg.quantity;
        }
        true
    }

    /// Scales the strategy by `delta` whole ratio units (`+1` or `-1` times the GCD-reduced
    /// base ratio of the legs), keeping ratio strategies like `1:-2:1` Butterflies proportional
    /// (`1:-2:1 ↔ 2:-4:2`). Rejects if the multiplier would drop to `<= 0` or any leg exceed `999`.
    pub fn scale_qty(&mut self, delta: i32) -> bool {
        fn gcd(mut a: i32, mut b: i32) -> i32 {
            while b != 0 {
                let t = a % b;
                a = b;
                b = t;
            }
            a.max(1)
        }
        if self.0.is_empty() || delta == 0 {
            return false;
        }
        let mult = self
            .0
            .iter()
            .map(|leg| leg.quantity.abs())
            .reduce(gcd)
            .unwrap_or(1)
            .max(1);
        let Some(next_mult) = mult.checked_add(delta) else {
            return false;
        };
        if next_mult <= 0 {
            return false;
        }
        let mut next = Vec::with_capacity(self.0.len());
        for leg in &self.0 {
            let base = leg.quantity / mult;
            let Some(q) = base.checked_mul(next_mult) else {
                return false;
            };
            if q == 0 || q.abs() > 999 {
                return false;
            }
            next.push(q);
        }
        for (leg, q) in self.0.iter_mut().zip(next) {
            leg.quantity = q;
        }
        true
    }

    /// Shifts every leg in the basket by `delta` strike steps (`+1` up, `-1` down) within its chain.
    pub fn shift_strikes(&mut self, snapshot: &Snapshot, delta: isize) -> bool {
        if self.0.is_empty() || delta == 0 {
            return false;
        }
        let mut updated = Vec::with_capacity(self.0.len());
        for leg in &self.0 {
            let Some(chain) = snapshot.chain(&leg.contract.expiry) else {
                return false;
            };
            let Ok(idx) = chain
                .rows
                .binary_search_by(|r| r.strike.total_cmp(&leg.contract.strike))
            else {
                return false;
            };
            let Some(next_idx) = idx.checked_add_signed(delta) else {
                return false;
            };
            let Some(contract) = chain.rows.get(next_idx).and_then(|r| r.contract(leg.contract.right)) else {
                return false;
            };
            updated.push(Leg {
                contract: contract.clone(),
                quantity: leg.quantity,
            });
        }
        self.0 = updated;
        true
    }

    /// Widens (`delta > 0`) or narrows (`delta < 0`) multi-leg spreads by moving lower strikes
    /// away from / toward the midpoint and upper strikes symmetrically.
    pub fn widen_spread(&mut self, snapshot: &Snapshot, delta: isize) -> bool {
        if self.0.len() < 2 || delta == 0 {
            return false;
        }
        let min_k = self.0.iter().map(|l| l.contract.strike).fold(f64::INFINITY, f64::min);
        let max_k = self.0.iter().map(|l| l.contract.strike).fold(f64::NEG_INFINITY, f64::max);
        let mid_k = (min_k + max_k) * 0.5;
        let single_strike = (max_k - min_k).abs() < 1e-9;
        let mut next = Self::default();
        for leg in &self.0 {
            let Some(chain) = snapshot.chain(&leg.contract.expiry) else {
                return false;
            };
            let Ok(idx) = chain
                .rows
                .binary_search_by(|r| r.strike.total_cmp(&leg.contract.strike))
            else {
                return false;
            };
            let step = if single_strike {
                // Straddle at one strike: widen pushes Calls up and Puts down.
                if leg.contract.right == Right::Call {
                    delta
                } else {
                    -delta
                }
            } else if (leg.contract.strike - mid_k).abs() < 1e-9 {
                // Anchored center body (e.g. Butterfly): stays fixed while wings move.
                0
            } else if leg.contract.strike < mid_k {
                -delta
            } else {
                delta
            };
            let Some(next_idx) = idx.checked_add_signed(step) else {
                return false;
            };
            let Some(contract) = chain.rows.get(next_idx).and_then(|r| r.contract(leg.contract.right)) else {
                return false;
            };
            if !next.adjust(contract, leg.quantity) {
                return false;
            }
        }
        if next.0.len() != self.0.len() {
            return false;
        }
        *self = next;
        true
    }

    /// Nudges a single leg's strike up or down by `delta` steps in its chain.
    pub fn nudge_leg_strike(&mut self, snapshot: &Snapshot, index: usize, delta: isize) -> bool {
        let Some(leg) = self.0.get(index) else {
            return false;
        };
        if delta == 0 {
            return false;
        }
        let Some(chain) = snapshot.chain(&leg.contract.expiry) else {
            return false;
        };
        let Ok(idx) = chain
            .rows
            .binary_search_by(|r| r.strike.total_cmp(&leg.contract.strike))
        else {
            return false;
        };
        let Some(next_idx) = idx.checked_add_signed(delta) else {
            return false;
        };
        let Some(contract) = chain.rows.get(next_idx).and_then(|r| r.contract(leg.contract.right)) else {
            return false;
        };
        let qty = leg.quantity;
        // Avoid duplicating an existing contract on another leg.
        if self
            .0
            .iter()
            .enumerate()
            .any(|(i, other)| i != index && other.contract.id == contract.id)
        {
            return false;
        }
        self.0[index] = Leg {
            contract: contract.clone(),
            quantity: qty,
        };
        true
    }

    /// Total signed extrinsic (time) value per unit across all legs.
    pub fn extrinsic(&self, snapshot: &Snapshot) -> Option<f64> {
        self.0.first()?;
        let spot = snapshot.spot_price()?;
        let mut sum = 0.0_f64;
        for leg in &self.0 {
            let tv = snapshot.quote(&leg.contract)?.figures(Some(spot))[Column::TimeValue]?;
            sum += tv.value * f64::from(leg.quantity);
        }
        sum.is_finite().then_some(sum)
    }

    /// Estimated Probability of Profit (`0.0..=1.0`) at the front expiry using a lognormal
    /// terminal distribution parameterized by the front expiry's ATM IV.
    pub fn pop(&self, snapshot: &Snapshot, net_entry: f64) -> Option<f64> {
        let spot = snapshot.spot_price()?.value;
        if spot <= 0.0 {
            return None;
        }
        let front_expiry = self
            .0
            .iter()
            .min_by_key(|leg| leg.contract.expiry.day)
            .map(|leg| &leg.contract.expiry)?;
        let iv = snapshot
            .atm_iv(front_expiry)
            .or_else(|| {
                self.0
                    .first()
                    .and_then(|leg| snapshot.quote(&leg.contract)?.figures(snapshot.spot_price())[Column::Iv])
            })?
            .value;
        if !iv.is_finite() || iv <= 0.0 {
            return None;
        }
        let years = local_charts_market_core::market::option_price::years_to_expiry(
            front_expiry.day,
            snapshot.now_ms,
        )
        .max(1.0 / 365.0);
        let legs = self.payoff_legs(snapshot)?;
        let multiplier = self.0.first()?.contract.expiry.series.multiplier;
        let sigma = iv * years.sqrt();
        let drift = (local_charts_market_core::market::option_price::RISK_FREE_RATE - 0.5 * iv * iv)
            * years;
        let cdf_spot = |s: f64| -> f64 {
            if s <= 0.0 {
                0.0
            } else {
                math::normal_cdf(((s / spot).ln() - drift) / sigma)
            }
        };

        // Single-expiry strategies are exact piecewise-linear functions of terminal spot:
        // integrate the exact lognormal probability over every positive payoff interval using Φ(z).
        if !legs.iter().any(|l| l.remaining.is_some()) {
            let summary = math::payoff_summary(&legs, net_entry, multiplier, spot)?;
            let mut cuts = vec![0.0_f64];
            for leg in &legs {
                cuts.push(leg.strike);
            }
            cuts.extend(summary.breakevens);
            cuts.sort_unstable_by(f64::total_cmp);
            cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

            let mut prob = 0.0_f64;
            for pair in cuts.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let mid = (a + b) * 0.5;
                if math::payoff(&legs, net_entry, multiplier, mid).is_some_and(|pnl| pnl > 0.0) {
                    prob += (cdf_spot(b) - cdf_spot(a)).max(0.0);
                }
            }
            if let Some(&last) = cuts.last() {
                let slope_inf: f64 = legs
                    .iter()
                    .filter(|l| l.right == Right::Call)
                    .map(|l| f64::from(l.quantity) * multiplier)
                    .sum();
                let tail_positive = if slope_inf.abs() > 1e-9 {
                    slope_inf > 0.0
                } else {
                    math::payoff(&legs, net_entry, multiplier, last + spot.max(1.0))
                        .is_some_and(|pnl| pnl > 0.0)
                };
                if tail_positive {
                    prob += (1.0 - cdf_spot(last)).max(0.0);
                }
            }
            return Some(prob.clamp(0.0, 1.0));
        }

        // Deferred / calendar strategies: high-resolution normal quadrature with sub-bin
        // linear interpolation across zero crossings.
        const STEPS: usize = 600;
        const Z_MAX: f64 = 5.0;
        let dz = (2.0 * Z_MAX) / STEPS as f64;
        let mut prob = 0.0_f64;
        let mut prev_z = -Z_MAX;
        let mut prev_pnl = math::payoff(
            &legs,
            net_entry,
            multiplier,
            spot * (drift + sigma * prev_z).exp(),
        )?;
        for i in 1..=STEPS {
            let z = -Z_MAX + i as f64 * dz;
            let pnl = math::payoff(&legs, net_entry, multiplier, spot * (drift + sigma * z).exp())?;
            if prev_pnl > 0.0 && pnl > 0.0 {
                prob += math::normal_cdf(z) - math::normal_cdf(prev_z);
            } else if prev_pnl > 0.0 && pnl <= 0.0 {
                let frac = prev_pnl / (prev_pnl - pnl);
                let z_cross = prev_z + frac * dz;
                prob += (math::normal_cdf(z_cross) - math::normal_cdf(prev_z)).max(0.0);
            } else if prev_pnl <= 0.0 && pnl > 0.0 {
                let frac = (-prev_pnl) / (pnl - prev_pnl);
                let z_cross = prev_z + frac * dz;
                prob += (math::normal_cdf(z) - math::normal_cdf(z_cross)).max(0.0);
            }
            prev_z = z;
            prev_pnl = pnl;
        }
        Some(prob.clamp(0.0, 1.0))
    }

    /// Signed net entry price using quote mid (falling back to `last` in Analysis mode).
    /// Positive means net debit, negative means net credit.
    pub fn analysis_net(&self, snapshot: &Snapshot) -> Option<(f64, i64)> {
        self.0.first()?;
        self.0
            .iter()
            .try_fold((0.0_f64, i64::MAX), |(net, at), leg| {
                let q = snapshot.quote(&leg.contract)?;
                let fig = q.mid().or(q.data[Column::Last])?;
                let next = net + fig.value * f64::from(leg.quantity);
                next.is_finite().then_some((next, at.min(fig.at_ms)))
            })
    }

    /// Theoretical Black-Scholes inputs for T+0 curve plotting.
    pub fn t0_legs(&self, snapshot: &Snapshot) -> Option<Vec<(math::Model, f64, i32)>> {
        let spot = snapshot.spot_price()?;
        self.0
            .iter()
            .map(|leg| {
                let c = &leg.contract;
                if matches!(c.expiry.series.underlying.asset, Asset::Future { .. }) {
                    return None;
                }
                let iv = snapshot.quote(c)?.figures(Some(spot))[Column::Iv]?;
                let years = local_charts_market_core::market::option_price::years_to_expiry(
                    c.expiry.day,
                    snapshot.now_ms,
                );
                let model = math::Model {
                    spot: spot.value,
                    strike: c.strike,
                    right: c.right,
                    years,
                    rate: local_charts_market_core::market::option_price::RISK_FREE_RATE,
                    yield_rate: 0.0,
                };
                Some((model, iv.value, leg.quantity))
            })
            .collect()
    }

    pub fn preset(
        strategy: Strategy,
        front: &Chain,
        spot: Figure,
        back: Option<&Chain>,
    ) -> Option<Self> {
        Figure::price(spot.value, spot.at_ms)?;
        let atm = front.nearest(Some(spot));
        let mut basket = Self::default();
        for &(offset, right, qty) in strategy.legs() {
            let mut row = front.rows.get(atm.checked_add_signed(offset)?)?;
            if strategy == Strategy::Calendar && qty > 0 {
                let back = back.filter(|c| {
                    c.expiry.day > front.expiry.day && c.expiry.series == front.expiry.series
                })?;
                row = back.rows.iter().find(|r| r.strike == row.strike)?;
            }
            if !basket.adjust(row.contract(right)?, qty) {
                return None;
            }
        }
        (basket.0.len() == strategy.legs().len()).then_some(basket)
    }

    pub fn price(&self, snapshot: &Snapshot) -> Option<(Spread, i64)> {
        self.0.first()?;
        self.0
            .iter()
            .try_fold((Spread::default(), i64::MAX), |(spread, at), leg| {
                let data = &snapshot.quote(&leg.contract)?.data;
                let (bid, ask) = (data[Column::Bid]?, data[Column::Ask]?);
                Some((
                    spread.add(leg.quantity, bid.value, ask.value)?,
                    at.min(bid.at_ms).min(ask.at_ms),
                ))
            })
    }

    /// Greek per unit, like the leg columns. A single missing leg means no total.
    pub fn greek(&self, snapshot: &Snapshot, column: Column) -> Option<Figure> {
        self.0.first()?;
        self.0.iter().try_fold(
            Figure {
                value: 0.,
                at_ms: i64::MAX,
                estimated: false,
            },
            |sum, leg| {
                let value = snapshot
                    .quote(&leg.contract)?
                    .figures(snapshot.spot_price())[column]?;
                sum.combine(value, sum.value + value.value * f64::from(leg.quantity))
            },
        )
    }

    pub fn payoff_legs(&self, snapshot: &Snapshot) -> Option<Vec<PayoffLeg>> {
        let front = self.0.iter().map(|leg| leg.contract.expiry.day).min()?;
        self.0
            .iter()
            .map(|leg| {
                let c = &leg.contract;
                let remaining = if c.expiry.day == front {
                    None
                } else {
                    if matches!(c.expiry.series.underlying.asset, Asset::Future { .. }) {
                        return None;
                    }
                    let iv = snapshot.quote(c)?.figures(snapshot.spot_price())[Column::Iv]?;
                    let model = math::Model {
                        years: (c.expiry.day - front) as f64 / 365.,
                        rate: local_charts_market_core::market::option_price::RISK_FREE_RATE,
                        yield_rate: 0.,
                        spot: snapshot.spot_price()?.value,
                        right: c.right,
                        strike: c.strike,
                    };
                    Some((model, iv.value))
                };
                Some(PayoffLeg {
                    right: c.right,
                    strike: c.strike,
                    quantity: leg.quantity,
                    remaining,
                })
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub revision: u64,
    pub generation: u64,
    pub leg: Leg,
    pub price: Figure,
}

impl Seen {
    /// Another row may tick while a button is held. Compare the contract
    /// and executable price actually shown, including their generation and time.
    pub fn unchanged(&self, next: &Self) -> bool {
        self.generation == next.generation && self.leg == next.leg && self.price == next.price
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Open(Arc<Contract>),
    Prefill(Seen),
    /// Review a guaranteed IBKR BAG with one price, never individual orders.
    /// Net ask values this exact signed set of legs, including credits.
    ReviewCombo {
        legs: Vec<Seen>,
        net: Spread,
    },
    Reconnect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    Inactive,
    Canadian,
    UnknownListing,
    Feed,
    Missing,
    Stale,
    Expired,
    Incomplete,
}

impl Snapshot {
    /// Keep an old leg visible for removal, but never revive it with a quote
    /// after its listing vanished or its contract details changed.
    pub fn listed(&self, c: &Contract) -> bool {
        self.has_expiry(&c.expiry) && self.matches_details(c)
    }

    pub(super) fn matches_details(&self, c: &Contract) -> bool {
        self.chain(&c.expiry).is_none_or(|chain| {
            chain
                .rows
                .binary_search_by(|row| row.strike.total_cmp(&c.strike))
                .ok()
                .and_then(|i| chain.rows[i].contract(c.right))
                .is_some_and(|current| current.as_ref() == c)
        })
    }

    /// A quote can outlast its grant. Require both sources to agree
    /// before indicating a live price or preparing a draft.
    pub fn live(&self, q: &Quote) -> bool {
        self.lines.streaming() && !self.needs_opra && q.active && q.feed == Feed::Live
    }

    /// This can only prepare a draft. The ticket separately checks account,
    /// price rules and permissions before starting its own review.
    pub fn seen(&self, leg: &Leg) -> Result<Seen, Block> {
        if self.state != State::Ready || self.masked {
            return Err(Block::Inactive);
        }
        let c = &leg.contract;
        if !self.listed(c) {
            return Err(Block::Expired);
        }
        if !(1..=999).contains(&leg.quantity.unsigned_abs()) {
            return Err(Block::Incomplete);
        }
        match self.permission.get(&c.id).copied().unwrap_or_default() {
            Listing::Canadian => return Err(Block::Canadian),
            Listing::Unknown => return Err(Block::UnknownListing),
            Listing::Cleared => (),
        }
        let q = self.quote(c).ok_or(Block::Missing)?;
        if !self.live(q) {
            return Err(Block::Feed);
        }
        let bid = q.data[Column::Bid].ok_or(Block::Missing)?;
        let ask = q.data[Column::Ask].ok_or(Block::Missing)?;
        if q.mid().is_none() || ask.estimated || bid.estimated {
            return Err(Block::Missing);
        }
        if !q.prices_current(self.now_ms) {
            return Err(Block::Stale);
        }
        Ok(Seen {
            revision: self.revision,
            generation: self.generation,
            leg: leg.clone(),
            price: if leg.quantity > 0 { ask } else { bid },
        })
    }

    /// Check the drawer without allocating a draft on every paint. Explain
    /// the listing restriction even with just one leg selected.
    pub fn reviewable(&self, basket: &Basket) -> Result<Spread, Block> {
        if basket
            .legs()
            .iter()
            .any(|l| self.permission.get(&l.contract.id) == Some(&Listing::Canadian))
        {
            return Err(Block::Canadian);
        }
        if basket.legs().len() < 2 {
            return Err(Block::Incomplete);
        }
        for leg in basket.legs() {
            self.seen(leg)?;
        }
        basket.price(self).map(|(net, _)| net).ok_or(Block::Missing)
    }

    pub fn review(&self, basket: &Basket) -> Result<Action, Block> {
        let net = self.reviewable(basket)?;
        let legs = basket
            .legs()
            .iter()
            .map(|leg| self.seen(leg))
            .collect::<Result<_, _>>()?;
        Ok(Action::ReviewCombo { legs, net })
    }
}
