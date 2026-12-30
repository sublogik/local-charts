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
