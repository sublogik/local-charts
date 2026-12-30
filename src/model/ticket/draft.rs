//! Editable text and the immutable terms it produces.
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub kind: Kind,
    pub limit: String,
    pub trigger: String,
    pub trail: String,
    pub percent: bool,
    pub offset: String,
    pub trigger_method: Trigger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terms {
    pub kind: Kind,
    pub limit: Option<Number>,
    pub trigger: Option<Number>,
    pub trail: Option<Number>,
    pub percent: bool,
    pub offset: Option<Number>,
    pub trigger_method: Trigger,
}

impl Terms {
    pub fn price(self) -> Option<Number> {
        self.trigger.or(self.limit)
    }

    /// Move both prices of a stop limit together. IBKR ignores a change of
    /// trailing stop price alone. Keep the reference implied by the old stop
    /// and distance, and present the new distance for review as well.
    pub fn moved(self, side: Side, price: Number, route: &Route) -> Option<Self> {
        if !on_tick(&route.bands, price) || self.price() == Some(price) {
            return None;
        }
        let mut moved = self;
        if let Some(old) = self.trigger {
            let delta = price.checked_sub(old)?;
            moved.trigger = Some(price);
            if let Some(limit) = self.limit {
                moved.limit = Some(limit.checked_add(delta)?);
            }
            if self.kind.trailing() {
                let trail = self.trail?;
                let sell = side == Side::Sell;
                let amount = if sell { -delta } else { delta };
                let change = if self.percent {
                    let factor =
                        Number::ONE_HUNDRED.checked_add(if sell { -trail } else { trail })?;
                    amount.checked_mul(factor)?.checked_div(old)?
                } else {
                    amount
                };
                moved.trail = Some(trail.checked_add(change)?.round_dp(10).normalize());
            }
        } else if self.limit.is_some() {
            moved.limit = Some(price);
        } else {
            return None;
        }
        let text = |v: Option<Number>| v.map(|n| n.to_string()).unwrap_or_default();
        let edited = Fields {
            kind: moved.kind,
            trigger: text(moved.trigger),
            limit: text(moved.limit),
            offset: text(moved.offset),
            trail: text(moved.trail),
            percent: moved.percent,
            trigger_method: moved.trigger_method,
        };
        (edited.terms(route).ok()? == moved && self.can_change_to(moved)).then_some(moved)
    }
}

impl Fields {
    pub fn terms(&self, route: &Route) -> Result<Terms, Issue> {
        let kind = self.kind;
        let price = |s: &str| {
            let n = positive(s).ok_or(Issue::Price)?;
            on_tick(&route.bands, n).then_some(n).ok_or(Issue::Tick)
        };
        if !valid_bands(&route.bands) {
            return Err(Issue::Rules);
        }
        let trail_limit = kind == Kind::TrailLimit;
        if trail_limit && (self.limit.is_empty() == self.offset.is_empty()) {
            return Err(Issue::Trail);
        }
        let limit = (kind.limit() || (trail_limit && self.offset.is_empty()))
            .then(|| price(&self.limit))
            .transpose()?;
        let trigger = kind.trigger().then(|| price(&self.trigger)).transpose()?;
        let offset = (kind == Kind::Relative || (trail_limit && self.limit.is_empty()))
            .then(|| price(&self.offset))
            .transpose()?;
        let percent = kind.trailing() && self.percent;
        let trail = if kind.trailing() {
            let n = positive(&self.trail).ok_or(Issue::Trail)?;
            if (percent && n >= Number::ONE_HUNDRED) || (!percent && !on_tick(&route.bands, n)) {
                return Err(Issue::Trail);
            }
            Some(n)
        } else {
            None
        };
        let trigger_method = if kind.trigger() {
            self.trigger_method
        } else {
            Trigger::Default
        };
        if trigger_method != Trigger::Default && !route.triggers.contains(&trigger_method) {
            return Err(Issue::Trigger);
        }
        Ok(Terms {
            kind,
            limit,
            trigger,
            trail,
            percent,
            offset,
            trigger_method,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub side: Side,
    pub fields: Fields,
    pub amount: String,
    pub dollars: bool,
    pub route: usize,
    pub tif: Tif,
    pub session: Session,
    pub existing: bool,
    pub method: Method,
    pub targets: Vec<Step>,
    pub stops: Vec<Step>,
    pub exit_tif: Tif,
    pub stage: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            side: Side::Buy,
            fields: Fields::default(),
            amount: String::new(),
            dollars: false,
            route: 0,
            tif: Tif::Day,
            session: Session::Regular,
            existing: false,
            method: Method::Naked,
            targets: vec![],
            stops: vec![],
            exit_tif: Tif::Gtc,
            stage: false,
        }
    }
}

/// A preset has no side, account, prices, permission, exits or active state.
/// It is applied only on deliberate selection and works across contracts by
/// route name, never by the position of a venue in a picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: Text,
    pub product: Product,
    pub kind: Kind,
    pub session: Session,
    pub route: Text,
    pub trigger: Trigger,
    pub tif: Tif,
    pub amount: Number,
    pub dollars: bool,
}

impl Preset {
    pub fn capture(r: &Request) -> Option<Self> {
        let entry = r.entry?;
        Some(Self {
            name: Text::default(),
            product: r.market.contract.product,
            kind: entry.kind,
            session: r.session,
            route: r.route.clone(),
            trigger: entry.trigger_method,
            tif: r.tif,
            amount: r
                .conversion
                .as_ref()
                .map_or(Number::from(r.quantity), |v| v.dollars),
            dollars: r.conversion.is_some(),
        })
    }

    pub fn apply(&self, d: &mut Draft, s: &Snapshot) -> Result<(), Issue> {
        if d.existing || self.product != s.market.contract.product {
            return Err(Issue::Preset);
        }
        let route = s.market.route(&self.route)?;
        s.market.allows(route, self.kind, self.tif, self.session)?;
        s.market.window(self.session, s.now)?;
        if matches!(self.tif,Tif::Gtd(t) if t<=s.now) {
            return Err(Issue::Expired);
        }
        if self.trigger != Trigger::Default
            && (!self.kind.trigger() || !route.triggers.contains(&self.trigger))
        {
            return Err(Issue::Trigger);
        }
        if !valid_price(self.amount) || (!self.dollars && whole(self.amount).is_none()) {
            return Err(Issue::Size);
        }
        if self.dollars && !s.market.contract.usd_sizing() {
            return Err(Issue::Dollars);
        }
        let index = s
            .market
            .routes
            .iter()
            .position(|r| r.name == self.route)
            .ok_or(Issue::Route)?;
        d.route = index;
        d.fields.kind = self.kind;
        d.fields.trigger_method = self.trigger;
        d.tif = self.tif;
        d.session = self.session;
        d.amount = self.amount.to_string();
        d.dollars = self.dollars;
        Ok(())
    }
}

impl Contract {
    pub fn usd_sizing(&self) -> bool {
        self.currency.as_ref() == "USD"
            && self.product == Product::Stock
            && self.multiplier == Number::ONE
            && self.magnifier == 1
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversion {
    pub price: Number,
    pub dollars: Number,
    pub left: Number,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub period: TradingPeriod,
    pub layout: Layout,
    pub identity: Identity,
    pub market: Arc<Market>,
    pub revision: u64,
    pub unconfirmed: bool,
    pub held: Number,
    pub orders: Orders,
    pub reserved: Number,
    pub protected: Number,
    pub route: Text,
    pub session: Session,
    pub window: Window,
    pub tif: Tif,
    /// Direction of the position for exits on an existing holding.
    pub side: Side,
    pub quantity: u32,
    pub conversion: Option<Conversion>,
    pub entry: Option<Terms>,
    pub reference: Number,
    pub notional: Number,
    pub exits: Exits,
    pub gap_limit: GapLimit,
    pub stage: bool,
    /// Quick orders bind the displayed BBO. A change to either side voids it.
    pub quick: Option<(Number, Number, Time)>,
}

impl Draft {
    pub fn quantity(
        &self,
        contract: &Contract,
        price: Number,
    ) -> Result<(u32, Option<Conversion>), Issue> {
        let amount = positive(&self.amount).ok_or(Issue::Size)?;
        if !self.dollars {
            return Ok((whole(amount).ok_or(Issue::Size)?, None));
        }
        if !contract.usd_sizing() || !valid_price(price) {
            return Err(Issue::Dollars);
        }
        let quantity = whole((amount / price).floor()).ok_or(Issue::Size)?;
        let left = amount - Number::from(quantity) * price;
        if left < Number::ZERO || left >= price {
            return Err(Issue::Size);
        }
        Ok((
            quantity,
            Some(Conversion {
                price,
                dollars: amount,
                left,
            }),
        ))
    }

    /// The conversion is a whole-share order based on the limit, or on
    /// the ask when there is no limit. A stop trigger is not a fill price.
    pub fn size(
        &self,
        s: &Snapshot,
        terms: Option<Terms>,
    ) -> Result<(u32, Option<Conversion>), Issue> {
        let basis = if !self.dollars {
            Number::ZERO
        } else {
            let entry = terms.ok_or(Issue::Dollars)?;
            match entry.limit {
                Some(price) => price,
                None => s.bbo()?.1,
            }
        };
        self.quantity(&s.market.contract, basis)
    }

    pub fn request(&self, s: &Snapshot, quick: bool) -> Result<Request, Issue> {
        let held = s.book.position.held;
        let reducing = !held.is_zero() && (held > Number::ZERO) == (self.side == Side::Sell);
        s.writable(self.existing || reducing)?;
        let market = &s.market;
        let route = market.routes.get(self.route).ok_or(Issue::Route)?;
        if market.route(&route.name)? != route {
            return Err(Issue::Route);
        }
        if self.stage && (!market.proof.staging || self.existing || quick) {
            return Err(Issue::Stage);
        }
        let position = &s.book.position;
        let mut quick_quote = None;
        let (entry, reference) = if self.existing {
            if (position.held > Number::ZERO) != (self.side == Side::Buy) || quick || self.dollars {
                return Err(Issue::Position);
            }
            (
                None,
                position
                    .average
                    .filter(|n| valid_price(*n))
                    .ok_or(Issue::Position)?,
            )
        } else {
            let terms = self.fields.terms(route)?;
            market.allows(route, terms.kind, self.tif, self.session)?;
            if matches!(self.tif,Tif::Gtd(end) if end <= s.now) {
                return Err(Issue::Expired);
            }
            if quick {
                let (bid, ask) = s.bbo()?;
                if s.synthetic
                    || !(terms.kind == Kind::Market
                        || (terms.kind == Kind::Limit
                            && terms.limit == Some(if self.side == Side::Buy { ask } else { bid })))
                {
                    return Err(Issue::Moved);
                }
                let seen = [s.quote.bid.as_ref(), s.quote.ask.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|level| level.at.min(level.received))
                    .min()
                    .ok_or(Issue::Quote)?;
                quick_quote = Some((bid, ask, seen));
            }
            let reference = if let Some(price) = terms.limit.or(terms.trigger) {
                price
            } else {
                let (bid, ask) = s.bbo()?;
                if self.side == Side::Buy || self.dollars {
                    ask
                } else {
                    bid
                }
            };
            (Some(terms), reference)
        };
        let window = market.window(self.session, s.now)?;
        if (!self.existing && matches!(self.tif,Tif::Gtd(end) if end <= window.start))
            || ((!self.targets.is_empty() || !self.stops.is_empty())
                && matches!(self.exit_tif,Tif::Gtd(end) if end<=window.start))
        {
            return Err(Issue::Expired);
        }
        let (quantity, conversion) = self.size(s, entry)?;
        if self.existing && quantity > s.available()? {
            return Err(Issue::Excess);
        }
        if !self.existing && reducing {
            if Number::from(quantity) > held.abs() {
                return Err(Issue::Reversal);
            }
            // A normal manual close can request a reviewed shrink-and-restore
            // sequence. During uncertainty only free, confirmed units may move.
            if s.unconfirmed() && quantity > s.available()? {
                return Err(Issue::Excess);
            }
        }
        if matches!(self.exit_tif,Tif::Gtd(end) if end<=s.now)
            && (!self.stops.is_empty() || !self.targets.is_empty())
        {
            return Err(Issue::Expired);
        }
        let notional = market
            .contract
            .value(reference, quantity)
            .filter(|n| *n > Number::ZERO)
            .ok_or(Issue::Price)?;
        // A profitable stop may already be above cost. Only the live market
        // tells which side of a held position is a stop or target.
        let anchor = if self.existing {
            let (bid, ask) = s.bbo()?;
            if self.side == Side::Buy { bid } else { ask }
        } else {
            reference
        };
        let exits = self.exits(market, route, quantity, anchor, s.gap_limit)?;
        if entry.is_some()
            && !exits.coverage.slices.is_empty()
            && !position.held.is_zero()
            && (position.held > Number::ZERO) == (self.side == Side::Sell)
        {
            return Err(Issue::Excess);
        }
        let working = |side| s.book.orders.on_side(side);
        if (!self.existing && working(self.side) >= 15)
            || working(self.side.opposite()) + exits.working_count() > 15
        {
            return Err(Issue::Capacity);
        }
        let mut request = Request {
            period: s.book.period,
            layout: Layout::default(),
            identity: s.book.identity.clone(),
            market: market.clone(),
            revision: s.book.revision,
            unconfirmed: s.book.unconfirmed,
            held: position.held,
            orders: s.book.orders.clone(),
            reserved: position.reserved,
            protected: position.protected,
            route: route.name.clone(),
            session: self.session,
            window,
            tif: if self.existing {
                self.exit_tif
            } else {
                self.tif
            },
            side: self.side,
            quantity,
            conversion,
            entry,
            reference,
            notional,
            exits,
            gap_limit: s.gap_limit,
            stage: self.stage,
            quick: quick_quote,
        };
        request.layout = request.project()?;
        if s.unconfirmed()
            && request.legs().any(|leg| {
                request.orders.iter().any(|o| {
                    o.status == Status::Unconfirmed
                        && o.side == leg.side
                        && o.terms == leg.terms
                        && o.session == request.session
                        && o.tif == leg.tif
                        && o.total == Number::from(leg.quantity)
                })
            })
        {
            return Err(Issue::Unconfirmed);
        }
        Ok(request)
    }
}
