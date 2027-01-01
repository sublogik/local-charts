//! IBKR option chain shared by slots, tabs and windows. Days are exchange
//! calendar days since 1970-01-01. Times are Unix milliseconds of receipt.

mod catalog;
pub mod math;
mod pricing;
mod selection;
mod strategy;

use local_charts_market_core::DataSource;
use std::collections::HashMap;
use std::sync::Arc;

pub use catalog::Catalog;
pub use local_charts_market_core::market::option::Right;
pub use pricing::*;
pub use selection::*;
pub use strategy::*;

/// How the chain panel operates.
///
/// `Broker` enforces live-quote and listing-clearance rules for broker order drafts.
/// `Analysis` runs read-only chain inspection and multi-leg payoff analysis across
/// Yahoo, Alpaca, and IBKR without order submission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelMode {
    #[default]
    Broker,
    Analysis,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Index and Future variants used by broker option chains")
)]
pub enum Asset {
    Stock,
    Index,
    Future { exchange: Arc<str> },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Underlying {
    /// A real contract month for futures.
    pub id: i32,
    pub symbol: Arc<str>,
    pub currency: Arc<str>,
    pub asset: Asset,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub underlying: Arc<Underlying>,
    pub exchange: Arc<str>,
    pub class: Arc<str>,
    pub multiplier: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expiry {
    pub series: Arc<Series>,
    pub day: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Contract {
    pub id: i32,
    pub expiry: Expiry,
    pub right: Right,
    pub strike: f64,
    pub local_symbol: Arc<str>,
    /// Route and listing are separate. A SMART route proves nothing about the listing.
    pub listing: Arc<str>,
    /// Market data units per currency unit.
    pub magnifier: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub strike: f64,
    pub call: Option<Arc<Contract>>,
    pub put: Option<Arc<Contract>>,
}

impl Row {
    pub fn contract(&self, right: Right) -> Option<&Arc<Contract>> {
        match right {
            Right::Call => self.call.as_ref(),
            Right::Put => self.put.as_ref(),
        }
    }
}

#[derive(Debug)]
pub struct Chain {
    pub expiry: Expiry,
    pub at_ms: i64,
    pub rows: Vec<Row>,
}

impl Chain {
    /// The rows are sorted by the adapter. Ties go to the lower strike.
    pub fn nearest(&self, spot: Option<Figure>) -> usize {
        let Some(spot) = spot else {
            return self.rows.len() / 2;
        };
        let i = self.rows.partition_point(|row| row.strike < spot.value);
        if i == 0 {
            0
        } else if i == self.rows.len()
            || spot.value - self.rows[i - 1].strike <= self.rows[i].strike - spot.value
        {
            i - 1
        } else {
            i
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "ReadOnly state used by broker option chains")
)]
pub enum State {
    Loading,
    Ready,
    Asleep,
    Lost(Arc<str>),
    ReadOnly(Arc<str>),
}

/// Supplied by the trading rules for this exact contract. Missing clearance
/// leaves the chain usable for prices and charts only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Listing {
    #[default]
    Unknown,
    Canadian,
    Cleared,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Position {
    pub at_ms: i64,
    pub quantity: f64,
    pub average: Option<f64>,
    pub working: f64,
    pub unprotected: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lines {
    pub open: usize,
    pub granted: usize,
    pub rotating_since_ms: Option<i64>,
}

impl Lines {
    pub fn streaming(self) -> bool {
        self.open > 0 && self.open <= self.granted
    }
}

/// One revision published by the host. A change of account or gateway starts
/// a new generation. A fresh revision alone doesn't refresh a figure.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub revision: u64,
    pub generation: u64,
    pub now_ms: i64,
    pub confirmed_ms: Option<i64>,
    pub today: i64,
    pub state: State,
    pub underlying: Arc<Underlying>,
    /// Currency units as in contract details, after any IBKR price magnifier.
    pub spot: Option<Figure>,
    pub change_pct: Option<Figure>,
    pub spot_feed: Feed,
    pub catalog_ms: Option<i64>,
    // The sleeping slice need not contain the ATM strike, or both sides.
    retained_iv: Option<(Expiry, Option<Figure>)>,
    pub expiries: Catalog,
    pub chains: Vec<Arc<Chain>>,
    pub quotes: HashMap<i32, Quote>,
    pub positions: HashMap<i32, Position>,
    pub permission: HashMap<i32, Listing>,
    pub lines: Lines,
    pub needs_opra: bool,
    pub masked: bool,
    pub mode: PanelMode,
    pub source: Option<DataSource>,
    pub unsupported_reason: Option<Arc<str>>,
}

impl Snapshot {
    pub fn loading(underlying: Arc<Underlying>, today: i64, now_ms: i64, generation: u64) -> Self {
        Self {
            revision: 0,
            generation,
            now_ms,
            today,
            underlying,
            state: State::Loading,
            confirmed_ms: None,
            catalog_ms: None,
            retained_iv: None,
            spot: None,
            spot_feed: Feed::Unknown,
            change_pct: None,
            expiries: Catalog::default(),
            chains: Vec::new(),
            quotes: HashMap::new(),
            positions: HashMap::new(),
            permission: HashMap::new(),
            lines: Lines::default(),
            needs_opra: false,
            masked: false,
            mode: PanelMode::Broker,
            source: None,
            unsupported_reason: None,
        }
    }

    pub fn chain(&self, expiry: &Expiry) -> Option<&Chain> {
        self.chains
            .iter()
            .map(Arc::as_ref)
            .find(|c| c.expiry == *expiry && expiry.series.underlying == self.underlying)
    }

    #[inline]
    pub fn quote(&self, contract: &Contract) -> Option<&Quote> {
        self.quotes.get(&contract.id).filter(|q| {
            q.generation == self.generation
                && (std::ptr::eq(q.contract.as_ref(), contract)
                    || q.contract.as_ref() == contract)
        })
    }
}

#[cfg(test)]
pub mod tests;
