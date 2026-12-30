//! Shared, immutable inputs for the three IBKR book panels. No connection, clock or widgets.
mod depth;
mod grid;
mod tape;
#[cfg(test)]
mod tests;
mod volume;

pub use depth::*;
pub use grid::*;
pub use local_charts_market_core::depth::{Price, Side};
use std::sync::Arc;
pub use tape::*;

/// A qualified contract, never a display ticker or a continuous future.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Contract {
    pub conid: i32,
    pub symbol: Arc<str>,
    pub exchange: Arc<str>,
    pub currency: Arc<str>,
    pub product: Product,
    /// Contract quantity per lot, including fractional multipliers.
    pub multiplier: Price,
    /// Market data units per currency unit. For example, corn quotes are in cents.
    pub price_magnifier: i32,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Product {
    Stock(TapeCode),
    Future { expiry: u32 },
    Option { expiry: u32 },
}

impl Contract {
    pub fn notional(&self, price: Price, size: f64) -> f64 {
        price.as_f64() * size * self.multiplier.as_f64() / f64::from(self.price_magnifier)
    }

    pub fn tape(&self) -> TapeCode {
        match self.product {
            Product::Stock(code) => code,
            _ => TapeCode::Other,
        }
    }

    pub fn valid(&self) -> bool {
        self.conid > 0
            && self.price_magnifier > 0
            && valid_price(self.multiplier)
            && [&self.symbol, &self.exchange, &self.currency]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 64 && !s.contains(char::is_control))
            && match self.product {
                Product::Stock(_) => self.multiplier.units() == 10_i128.pow(Price::UNIT_SCALE),
                Product::Future { expiry } if (100001..=999912).contains(&expiry) => {
                    (1..=12).contains(&(expiry % 100))
                }
                Product::Future { expiry } | Product::Option { expiry } => {
                    use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
                    let n = i64::from(expiry);
                    let date = (n / 10000, n / 100 % 100, n % 100);
                    (1000..=9999).contains(&date.0)
                        && civil_from_days(days_from_civil(date.0, date.1, date.2)) == date
                }
            }
    }
}

/// Times here and below are UTC milliseconds. Price and size can change independently.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timed<T> {
    pub value: T,
    pub at: i64,
}

impl<T> Timed<T> {
    pub fn fresh(&self, now: i64) -> bool {
        self.at > 0 && (0..=5_000).contains(&now.saturating_sub(self.at))
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Quote {
    pub price: Option<Timed<Price>>,
    pub size: Option<Timed<f64>>,
    pub venue: Option<Timed<Arc<str>>>,
}

impl Quote {
    pub fn level(&self) -> Option<Level> {
        let price = self.price?;
        let size = self.size?;
        if !valid_price(price.value) || !valid_size(size.value) || price.at.min(size.at) <= 0 {
            return None;
        }
        Some(Level {
            price: price.value,
            size: size.value,
            at: price.at.min(size.at),
            venue: self
                .venue
                .as_ref()
                .map(|v| v.value.clone())
                .unwrap_or_default(),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Unknown,
    Live,
    Frozen,
    Delayed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quotes {
    pub mode: Mode,
    /// Completion of the last live quote drain. Price timestamps still
    /// identify the ticks themselves, including across quiet intervals.
    pub drained_at: Option<i64>,
    pub bid: Quote,
    pub ask: Quote,
    pub last: Quote,
    pub odd_bid: Quote,
    pub odd_ask: Quote,
    pub volume: Option<Timed<f64>>,
}

impl Quotes {
    pub fn live_pair(&self, now: i64) -> Option<Pair> {
        let bid = self.bid.price?;
        let ask = self.ask.price?;
        let current = |price: Timed<Price>| {
            let at = self.drained_at.unwrap_or(price.at).max(price.at);
            price.at > 0 && valid_price(price.value) && Timed { at, ..price }.fresh(now)
        };
        (self.mode == Mode::Live && current(bid) && current(ask) && bid.value < ask.value)
            .then_some(Pair { bid, ask })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pair {
    pub bid: Timed<Price>,
    pub ask: Timed<Price>,
}

/// Well inside the range of fixed-point arithmetic, even when zoomed out.
pub fn valid_price(price: Price) -> bool {
    (1..=10_i128.pow(27)).contains(&price.units())
}

pub fn valid_size(size: f64) -> bool {
    size > 0.0 && size <= 1e15
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DepthFeed {
    Waiting,
    Resetting,
    Level2,
    NoPermission,
    Full,
    Interrupted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SalesFeed {
    Live,
    Volume,
    Options,
    Cooldown { until: i64 },
    Unavailable,
}

/// A local timeout or a gap has no IBKR error number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FeedError {
    Refused(i32),
    Interrupted,
}

/// One per qualified route. A publisher updates these on a worker, then hands out shared reads.
#[derive(Clone)]
pub struct Market {
    pub contract: Contract,
    pub revision: u64,
    /// The worker reached its batch limit and may still be behind the live book.
    pub catching_up: bool,
    pub depth_at: Option<i64>,
    pub sales_at: Option<i64>,
    pub quote_error: Option<FeedError>,
    pub sales_error: Option<FeedError>,
    pub quotes: Quotes,
    pub depth_feed: DepthFeed,
    pub sales_feed: SalesFeed,
    pub book: Depth,
    pub tape: Tape,
    pub venues: Arc<[Arc<str>]>,
    /// Recognised suppliers from notice 2152. This may arrive before qualification.
    pub suppliers: Arc<[Arc<str>]>,
    pub additional: Arc<[Arc<str>]>,
}

impl Market {
    pub fn new(contract: Contract) -> Self {
        Self {
            contract,
            revision: 0,
            catching_up: false,
            depth_at: None,
            sales_at: None,
            quote_error: None,
            sales_error: None,
            quotes: Quotes::default(),
            depth_feed: DepthFeed::Waiting,
            sales_feed: SalesFeed::Unavailable,
            book: Depth::default(),
            tape: Tape::default(),
            venues: Arc::default(),
            suppliers: Arc::default(),
            additional: Arc::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Wants {
    pub quote: bool,
    pub depth: bool,
    pub odd_lots: bool,
    pub sales: bool,
}
