//! A root is always qualified. In particular, a list entry is never a stock
//! found by a free-text search or a different contract with the same ticker.

use local_charts_market_core::market::ibkr_listing::{FUTURE_ROOTS, Kind, Listing};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// (Exchange, displayed root, IBKR symbol). One mapping in both directions
/// so a search or linked symbol cannot duplicate a preset's quote lines.
const ALIASES: &[(&str, &str, &str)] = &[
    ("CME", "6E", "EUR"),
    ("CME", "6J", "JPY"),
    ("CME", "6B", "GBP"),
    ("CME", "6C", "CAD"),
    ("CME", "6A", "AUD"),
    ("CME", "6S", "CHF"),
    ("CFE", "VX", "VIX"),
];

#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "RootFields")]
pub struct Root {
    symbol: Arc<str>,
    exchange: Arc<str>,
    currency: Arc<str>,
}

#[derive(Deserialize)]
struct RootFields {
    symbol: String,
    exchange: String,
    currency: String,
}

impl TryFrom<RootFields> for Root {
    type Error = &'static str;

    fn try_from(r: RootFields) -> Result<Self, Self::Error> {
        Self::new(&r.symbol, &r.exchange, &r.currency).ok_or("invalid futures root")
    }
}

impl Root {
    // Fits a slash, root (16), 1!, venue (32), three-letter currency and spaces.
    pub const MAX_INPUT: usize = 64;

    pub fn new(symbol: &str, exchange: &str, currency: &str) -> Option<Self> {
        let symbol = symbol.trim().to_ascii_uppercase();
        let exchange = exchange.trim().to_ascii_uppercase();
        let currency = currency.trim().to_ascii_uppercase();
        if symbol.len() > 16
            || !symbol.bytes().all(|b| b.is_ascii_alphanumeric())
            || !exchange.is_ascii()
            || currency.len() != 3
            || !currency.is_ascii()
            || exchange == "SMART"
        {
            return None;
        }
        // The listing parser checks each component. Keep separators out
        // of the currency and reject non-ASCII before its Unicode uppercase
        // conversion can turn a different input into a valid identifier.
        Listing::id_for(Kind::Future, &symbol, &exchange, &currency, 1)?;
        let display = ALIASES
            .iter()
            .find(|(venue, _, ib)| *venue == exchange && *ib == symbol)
            .map_or(symbol.as_str(), |(_, display, _)| *display);
        Some(Self {
            symbol: display.into(),
            exchange: exchange.into(),
            currency: currency.into(),
        })
    }

    /// The short form is only for a known family. A custom one must name
    /// both venue and currency, e.g. "HSI HKFE HKD".
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > Self::MAX_INPUT || text.contains(['\n', '\r']) {
            return None;
        }
        let mut parts = text.split_whitespace();
        let raw = parts.next()?;
        let name = raw.strip_prefix('/').unwrap_or(raw);
        let name = name.strip_suffix("1!").unwrap_or(name);
        match (parts.next(), parts.next(), parts.next()) {
            (Some(exchange), Some(currency), None) => Self::new(name, exchange, currency),
            (None, None, None) => Self::known(name),
            _ => None,
        }
    }

    fn known(name: &str) -> Option<Self> {
        if let Some(&(venue, display, _)) = ALIASES
            .iter()
            .find(|(_, _, ib)| name.eq_ignore_ascii_case(ib))
        {
            return Self::new(display, venue, "USD");
        }
        if matches!(name.to_ascii_uppercase().as_str(), "BTC" | "ETH") {
            return Self::new(name, "CME", "USD");
        }
        let &(symbol, exchange, currency) = FUTURE_ROOTS
            .iter()
            .find(|(symbol, _, _)| name.eq_ignore_ascii_case(symbol))?;
        Self::new(symbol, exchange, currency)
    }

    pub fn symbol(&self) -> &str {
        &self.symbol
    }
    pub fn exchange(&self) -> &str {
        &self.exchange
    }
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// CME currency futures are looked up by the underlying currency, not
    /// the ticker printed on the contract (ibapi wire facts, 6E).
    pub fn ib_symbol(&self) -> &str {
        ALIASES
            .iter()
            .find(|(venue, display, _)| *venue == self.exchange() && *display == self.symbol())
            .map_or(self.symbol(), |(_, _, ib)| *ib)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum Category {
    #[default]
    Indices,
    Energy,
    Metals,
    Rates,
    Currencies,
    Crypto,
    Grains,
}

impl Category {
    pub const ALL: [Self; 7] = [
        Self::Indices,
        Self::Energy,
        Self::Metals,
        Self::Rates,
        Self::Currencies,
        Self::Crypto,
        Self::Grains,
    ];

    pub fn roots(self) -> impl Iterator<Item = Root> {
        let names: &[&str] = match self {
            Self::Indices => &["ES", "MES", "NQ", "MNQ", "YM", "MYM", "RTY", "M2K", "VXM"],
            Self::Energy => &["CL", "MCL", "NG", "RB", "HO"],
            Self::Metals => &["GC", "MGC", "SI", "SIL", "HG"],
            Self::Rates => &["ZB", "ZN", "ZF", "ZT"],
            Self::Currencies => &["6E", "6J", "6B", "6C", "6A", "6S"],
            Self::Crypto => &["BTC", "MBT", "ETH", "MET"],
            Self::Grains => &["ZC", "ZW", "ZS"],
        };
        names.iter().filter_map(|name| Root::known(name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub roots: Vec<Root>,
}

impl Group {
    pub const MAX_NAME: usize = 36;
    pub const MAX_ROOTS: usize = 64;
    pub const MAX_INPUT: usize = Self::MAX_ROOTS * (Root::MAX_INPUT + 2);
    pub const MAX_GROUPS: usize = 24;

    pub fn valid(&self) -> bool {
        !self.name.is_empty()
            && self.name.trim() == self.name
            && self.name.chars().count() <= Self::MAX_NAME
            && !self.name.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            && (1..=Self::MAX_ROOTS).contains(&self.roots.len())
            && self
                .roots
                .iter()
                .enumerate()
                .all(|(i, root)| !self.roots[..i].contains(root))
    }
}
