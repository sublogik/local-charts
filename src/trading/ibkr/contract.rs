//! What is held or traded. A number alone never says it: the same company has one IBKR number per
//! listing, and a price means nothing without its currency.

use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
use local_charts_market_core::market::ibkr_listing::{self, Listing};
use local_charts_market_core::market::option;
use local_charts_market_core::{DataSource, InstrumentId};
use serde::{Deserialize, Serialize};

/// The identity of an instrument at IBKR. `conid` alone tells two instruments apart; the rest is
/// carried so that no price or size is ever read without them.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ContractId {
    pub conid: i32,
    pub exchange: String,
    pub currency: String,
    /// `yyyymmdd`, or `yyyymm` where IBKR says no more. Empty for what never expires.
    pub expiry: String,
    /// What a price of 1 is worth: 100 for most options, 1 for a share.
    pub multiplier: f64,
}

impl ContractId {
    /// Positions, orders and trades name the same instrument with different exchanges ("SMART",
    /// "TSX", nothing), so only the number is compared.
    pub fn is_same(&self, other: &Self) -> bool {
        self.conid == other.conid && self.conid != 0
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum AssetKind {
    #[default]
    Other,
    Stock,
    Option,
    Future,
    FutureOption,
    Forex,
    Index,
    Bond,
    Fund,
    Crypto,
    Cfd,
    Warrant,
    Event,
    /// Several legs traded as one.
    Combo,
}

impl AssetKind {
    /// IBKR's own tag, in the API and in Flex reports. Market data, so never translated.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Other => "OTHER",
            Self::Stock => "STK",
            Self::Option => "OPT",
            Self::Future => "FUT",
            Self::FutureOption => "FOP",
            Self::Forex => "CASH",
            Self::Index => "IND",
            Self::Bond => "BOND",
            Self::Fund => "FUND",
            Self::Crypto => "CRYPTO",
            Self::Cfd => "CFD",
            Self::Warrant => "WAR",
            Self::Event => "EC",
            Self::Combo => "BAG",
        }
    }

    pub fn of(code: &str) -> Self {
        [
            Self::Stock,
            Self::Option,
            Self::Future,
            Self::FutureOption,
            Self::Forex,
            Self::Index,
            Self::Bond,
            Self::Fund,
            Self::Crypto,
            Self::Cfd,
            Self::Warrant,
            Self::Event,
            Self::Combo,
        ]
        .into_iter()
        .find(|kind| kind.code() == code)
        .unwrap_or_default()
    }

    pub const fn is_option(self) -> bool {
        matches!(self, Self::Option | Self::FutureOption)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Contract {
    pub id: ContractId,
    pub kind: AssetKind,
    /// The ticker; the underlying's for an option or a future.
    pub symbol: String,
    /// The exchange's own name of the contract: `MESH7`, `AAPL  260116C00240000`.
    pub local_symbol: String,
    pub listing_exchange: String,
    pub strike: f64,
    /// `C` or `P` for an option.
    pub right: Option<char>,
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl Contract {
    /// What the ledger multiplies a price by. IBKR leaves it out for shares.
    pub fn multiplier(&self) -> f64 {
        if self.id.multiplier > 0.0 {
            self.id.multiplier
        } else if self.kind == AssetKind::Option {
            option::MULTIPLIER
        } else {
            1.0
        }
    }

    /// `AAPL`, `AAPL 16 Jan 26 240 C`, `MES Mar 27`: in English, as every market's name is.
    pub fn name(&self) -> String {
        match self.kind {
            AssetKind::Option | AssetKind::FutureOption | AssetKind::Warrant
                if self.strike > 0.0 =>
            {
                format!(
                    "{} {} {} {}",
                    self.symbol,
                    self.expiry_name(true),
                    option::strike_text(self.strike),
                    self.right.unwrap_or(' ')
                )
                .trim_end()
                .to_owned()
            }
            AssetKind::Future => format!("{} {}", self.symbol, self.expiry_name(false))
                .trim_end()
                .to_owned(),
            AssetKind::Forex => format!("{}.{}", self.symbol, self.id.currency),
            _ => self.symbol.clone(),
        }
    }

    fn expiry_name(&self, with_day: bool) -> String {
        let Some((year, month, day)) = split_date(&self.id.expiry) else {
            return self.id.expiry.clone();
        };
        let month = MONTHS[(month - 1) as usize];
        match day {
            Some(day) if with_day => format!("{day} {month} {:02}", year % 100),
            _ => format!("{month} {:02}", year % 100),
        }
    }

    /// The exchange that lists it, else the one it trades on; empty for `SMART`, which is IBKR's
    /// router and no place.
    pub fn venue(&self) -> &str {
        [self.listing_exchange.as_str(), self.id.exchange.as_str()]
            .into_iter()
            .find(|name| !name.is_empty() && *name != "SMART")
            .unwrap_or("")
    }

    /// The app's own market for this contract, which its charts and quotes go by. `None` for what
    /// the app cannot chart: a combo, an option outside the US chains, a contract IBKR did not
    /// name an exchange for.
    pub fn instrument(&self) -> Option<InstrumentId> {
        use ibkr_listing::Kind;
        let id = &self.id;
        let kind = match self.kind {
            AssetKind::Stock if self.is_domestic() => {
                return Some(InstrumentId::new(
                    DataSource::Ibkr,
                    DataSource::Ibkr.display_symbol(&self.symbol),
                ));
            }
            AssetKind::Option => {
                let occ: String = self
                    .local_symbol
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                return option::parse(&occ).map(|_| InstrumentId::new(DataSource::Ibkr, occ));
            }
            AssetKind::Stock => Kind::Stock,
            AssetKind::Future => Kind::Future,
            AssetKind::Forex => Kind::Forex,
            AssetKind::Index => Kind::Index,
            AssetKind::Bond => Kind::Bond,
            AssetKind::Fund => Kind::MutualFund,
            AssetKind::Crypto => Kind::Crypto,
            AssetKind::Cfd => Kind::Cfd,
            _ => return None,
        };
        let ticker = match self.kind {
            AssetKind::Future if !self.local_symbol.is_empty() => &self.local_symbol,
            _ => &self.symbol,
        };
        let exchange = match self.venue() {
            "" => id.exchange.as_str(),
            venue => venue,
        };
        Listing::id_for(kind, ticker, exchange, &id.currency, id.conid)
            .map(|symbol| InstrumentId::new(DataSource::Ibkr, symbol))
    }

    /// A US share, which the app names by its ticker alone (`ibkr::search` in the market crate has
    /// the same rule). A dollar share IBKR names no exchange for is taken for one.
    fn is_domestic(&self) -> bool {
        self.id.currency == "USD"
            && !self.symbol.is_empty()
            && matches!(
                self.venue(),
                "" | "NASDAQ" | "NYSE" | "AMEX" | "ARCA" | "NYSEARCA" | "BATS" | "IEX" | "ISLAND"
            )
    }
}

/// Year, month and, where it is there, day of `yyyymmdd` or `yyyymm`.
fn split_date(text: &str) -> Option<(i64, i64, Option<i64>)> {
    if !matches!(text.len(), 6 | 8) || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year = text[..4].parse().ok()?;
    let month: i64 = text[4..6].parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let day: Option<i64> = text.get(6..8).and_then(|day| day.parse().ok());
    if let Some(day) = day
        && civil_from_days(days_from_civil(year, month, day)) != (year, month, day)
    {
        return None;
    }
    Some((year, month, day))
}
