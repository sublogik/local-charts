//! Contract, route, permission and order ownership checks shared by all ticket surfaces.
use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    State,
    Privacy,
    Replay,
    Synthetic,
    Account,
    Canadian,
    UnknownListing,
    Contract,
    Live,
    Position,
    Unconfirmed,
    Conflict,
    Journal,
    Capacity,
    Session,
    Weekend,
    Type,
    ExtendedStop,
    Rules,
    Price,
    Tick,
    Trail,
    Size,
    Dollars,
    Quote,
    Moved,
    ExitSize,
    Excess,
    Reversal,
    ZeroStep,
    ExitSide,
    Method,
    NoExit,
    Pairs,
    SingleStop,
    Gap,
    Bracket,
    Stale,
    Incomplete,
    Refused,
    Changed,
    Foreign,
    Fraction,
    Expired,
    Margin,
    Route,
    Trigger,
    Stage,
    Preset,
    Duplicate,
}

impl Market {
    pub fn route(&self, name: &str) -> Result<&Route, Issue> {
        let mut matches = self.routes.iter().filter(|r| r.name.as_ref() == name);
        let route = matches.next().ok_or(Issue::Route)?;
        if name.trim().is_empty()
            || name != name.trim()
            || name.eq_ignore_ascii_case("overnight")
            || name.eq_ignore_ascii_case("early")
            || matches.next().is_some()
        {
            return Err(Issue::Route);
        }
        Ok(route)
    }

    pub fn allows(
        &self,
        route: &Route,
        kind: Kind,
        tif: Tif,
        session: Session,
    ) -> Result<(), Issue> {
        if let Tif::Gtd(end) = tif
            && jiff::Timestamp::from_millisecond(end).is_err()
        {
            return Err(Issue::Expired);
        }
        if session == Session::AllWeek && !self.proof.weekend {
            return Err(Issue::Weekend);
        }
        if matches!(session, Session::EarlyAndDay | Session::AllWeek)
            && (!self.proof.early
                || kind != Kind::Limit
                || route.name.as_ref() != "SMART"
                || self.contract.product != Product::Stock
                || self.contract.listing != Listing::Us)
        {
            return Err(Issue::Session);
        }
        if (kind.trigger() && !matches!(kind, Kind::MarketTouched | Kind::LimitTouched))
            && !matches!(tif, Tif::Day | Tif::Gtc | Tif::Gtd(_))
            && !(kind == Kind::StopLimit && tif == Tif::Ioc)
        {
            return Err(Issue::Type);
        }
        if matches!(kind, Kind::Market)
            && !matches!(tif, Tif::Day | Tif::Ioc | Tif::Fok | Tif::Open)
        {
            return Err(Issue::Type);
        }
        if session != Session::Regular {
            if !matches!(tif, Tif::Day | Tif::Gtc | Tif::Ioc) {
                return Err(Issue::Type);
            }
            if self.contract.product == Product::Option {
                return Err(Issue::Session);
            }
            if matches!(kind, Kind::Stop | Kind::Trail) {
                return Err(Issue::ExtendedStop);
            }
            if !matches!(kind, Kind::Limit | Kind::StopLimit | Kind::TrailLimit) {
                return Err(Issue::Type);
            }
        }
        if !route.choices.contains(&(kind, tif, session)) {
            return Err(Issue::Type);
        }
        Ok(())
    }

    pub fn window(&self, session: Session, now: Time) -> Result<Window, Issue> {
        let mut first = None;
        for &(_, w) in self.hours.iter().filter(|(s, _)| *s == session) {
            if w.start <= 0 || w.start >= w.end || jiff::Timestamp::from_millisecond(w.end).is_err()
            {
                return Err(Issue::Session);
            }
            if w.end > now && first.is_none_or(|old: Window| w.start < old.start) {
                first = Some(w);
            }
        }
        first.ok_or(Issue::Session)
    }
}

impl Contract {
    pub fn check_listing(&self) -> Result<(), Issue> {
        if self.listing == Listing::Canadian {
            return Err(Issue::Canadian);
        }
        let exchange = self.exchange.trim();
        if [
            "TSX",
            "TSE",
            "TSXV",
            "VENTURE",
            "VSE",
            "CSE",
            "CNSX",
            "CBOE CANADA",
            "NEO",
            "NEOE",
            "MX",
            "MONTREAL",
            "CDE",
            "XTSX",
            "XTSE",
            "XMOD",
        ]
        .iter()
        .any(|e| exchange.eq_ignore_ascii_case(e))
        {
            return Err(Issue::Canadian);
        }
        if ["", "SMART", "UNKNOWN", "OVERNIGHT"]
            .iter()
            .any(|e| exchange.eq_ignore_ascii_case(e))
        {
            return Err(Issue::UnknownListing);
        }
        match self.listing {
            Listing::Unknown => return Err(Issue::UnknownListing),
            Listing::OtherVerified(code)
                if !code.iter().all(u8::is_ascii_uppercase)
                    || matches!(&code, b"ZZ" | b"CA" | b"US") =>
            {
                return Err(Issue::UnknownListing);
            }
            _ => (),
        }
        Ok(())
    }
}

impl Book {
    /// Capture the quantities and linked orders for a gesture or command.
    /// A heartbeat or a live P&L update can refresh without moving an exit.
    pub fn same_exposure(&self, other: &Self) -> bool {
        self.identity == other.identity
            && self.conid == other.conid
            && self.revision == other.revision
            && self.period == other.period
            && self.position.held == other.position.held
            && self.position.reserved == other.position.reserved
            && self.position.protected == other.position.protected
            && self.orders == other.orders
            && self.unconfirmed == other.unconfirmed
    }
}

impl Snapshot {
    pub fn account_ok(&self) -> bool {
        let identity = &self.book.identity;
        let a = &identity.account;
        a.environment.is_some()
            && !a.code.trim().is_empty()
            && !a.currency.trim().is_empty()
            && !identity.endpoint.trim().is_empty()
            && identity.generation != 0
            && self.accounts.iter().filter(|v| v.code == a.code).count() == 1
            && self.accounts.contains(a)
    }

    pub fn access(&self) -> Result<(), Issue> {
        if self.state != State::Ready {
            return Err(Issue::State);
        }
        if self.privacy {
            return Err(Issue::Privacy);
        }
        if self.replay {
            return Err(Issue::Replay);
        }
        if !self.account_ok() {
            return Err(Issue::Account);
        }
        let c = &self.market.contract;
        c.check_listing()?;
        if self.market.as_of <= 0
            || self.market.as_of > self.now
            || jiff::Timestamp::from_millisecond(self.now).is_err()
        {
            return Err(Issue::Rules);
        }
        self.check_contract(c)
    }

    fn check_contract(&self, c: &Contract) -> Result<(), Issue> {
        if c.conid <= 0
            || self.book.conid != c.conid
            || c.symbol.trim().is_empty()
            || c.currency.trim().is_empty()
            || !valid_price(c.multiplier)
            || c.magnifier == 0
            || (c.product != Product::Stock
                && c.expiry.as_ref().is_none_or(|v| {
                    if !matches!(v.len(), 6 | 8) || !v.bytes().all(|b| b.is_ascii_digit()) {
                        return true;
                    }
                    let year = v[..4].parse::<i16>().unwrap_or(0);
                    let month = v[4..6].parse::<i8>().unwrap_or(0);
                    let day = if v.len() == 8 {
                        v[6..].parse::<i8>().unwrap_or(0)
                    } else {
                        1
                    };
                    year < 1000 || jiff::civil::Date::new(year, month, day).is_err()
                }))
            || c.last_trade.is_some_and(|end| end <= self.now)
        {
            return Err(Issue::Contract);
        }
        if self.book.identity.account.environment == Some(Environment::Live)
            && !self.market.proof.live
        {
            return Err(Issue::Live);
        }
        Ok(())
    }

    pub fn unconfirmed(&self) -> bool {
        self.book.unconfirmed || self.book.orders.unconfirmed()
    }

    pub fn writable(&self, reducing: bool) -> Result<(), Issue> {
        self.access()?;
        let b = &self.book;
        if !b.journal_ok {
            return Err(Issue::Journal);
        }
        if b.exercise_conflict {
            return Err(Issue::Conflict);
        }
        if !reducing && self.unconfirmed() {
            return Err(Issue::Unconfirmed);
        }
        if !fresh(b.complete_at, self.now, 5_000)
            || !fresh(b.position.at, self.now, 5_000)
            || b.position.reserved < Number::ZERO
            || b.position.protected < Number::ZERO
        {
            return Err(Issue::Position);
        }
        Ok(())
    }

    pub fn bbo(&self) -> Result<(Number, Number), Issue> {
        let q = &self.quote;
        if q.conid != self.market.contract.conid || q.delayed || q.halted {
            return Err(Issue::Quote);
        }
        let valid = |level: &Level| {
            valid_price(level.price)
                && fresh(level.at, self.now, 10_000)
                && fresh(level.received, self.now, 10_000)
        };
        match (&q.bid, &q.ask) {
            (Some(b), Some(a)) if valid(b) && valid(a) && b.price <= a.price => {
                Ok((b.price, a.price))
            }
            _ => Err(Issue::Quote),
        }
    }

    pub fn account_balances(&self) -> Option<&Balances> {
        let b = &self.balances;
        (b.identity.as_ref() == Some(&self.book.identity) && b.at > 0 && b.at <= self.now)
            .then_some(b)
    }

    pub fn available(&self) -> Result<u32, Issue> {
        let p = &self.book.position;
        let amount = p
            .held
            .abs()
            .checked_sub(p.committed())
            .ok_or(Issue::Excess)?;
        whole(amount.floor()).ok_or(Issue::Excess)
    }

    pub fn owned(&self, order: &Working, change: bool) -> Result<(), Issue> {
        self.access()?;
        if !order.owner || order.permanent_id <= 0 || order.status != Status::Working {
            return Err(Issue::Foreign);
        }
        if !fresh(self.book.complete_at, self.now, 5_000)
            || order.at <= 0
            || order.at > self.now
            || self.book.orders.unique(order.permanent_id) != Some(order)
        {
            return Err(Issue::Changed);
        }
        if change {
            let reducing = matches!(
                order.role,
                Role::Target(_) | Role::Stop(_) | Role::Master | Role::Sale
            ) && !self.book.position.held.is_zero()
                && (self.book.position.held > Number::ZERO) == (order.side == Side::Sell)
                && order
                    .total
                    .checked_sub(order.filled)
                    .is_some_and(|n| n <= self.book.position.held.abs());
            self.writable(reducing)?;
            let route = self.market.route(&order.route)?;
            self.market
                .allows(route, order.terms.kind, order.tif, order.session)?;
            let window = self.market.window(order.session, self.now)?;
            if matches!(order.tif,Tif::Gtd(end) if end <= self.now.max(window.start)) {
                return Err(Issue::Expired);
            }
            if !valid_bands(&route.bands) {
                return Err(Issue::Rules);
            }
            if whole(order.total).is_none()
                || order.filled < Number::ZERO
                || order.filled >= order.total
            {
                return Err(Issue::Fraction);
            }
        }
        Ok(())
    }
}
