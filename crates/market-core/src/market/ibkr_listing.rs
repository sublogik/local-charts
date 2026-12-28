//! Broker contract identity for stocks outside the original US SMART universe
//! and all non-stock chartable IBKR contracts (futures, indices, forex, commodities,
//! crypto, CFDs, mutual funds, bonds).
//! Keep old US stock symbols and 4-part non-US stock ids intact so existing charts,
//! cache keys, watchlists and quote requests round-trip unchanged.
use super::bucket::Grid;
use super::schedule::{self, Clock, Schedule};

/// Asset class carried by an IBKR contract id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Stock,
    Future,
    Index,
    Forex,
    Commodity,
    Crypto,
    Cfd,
    MutualFund,
    Bond,
}

impl Kind {
    /// Wire tag embedded before `con_id` for non-stock contract ids.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Stock => "STK",
            Self::Future => "FUT",
            Self::Index => "IND",
            Self::Forex => "CASH",
            Self::Commodity => "CMDTY",
            Self::Crypto => "CRYPTO",
            Self::Cfd => "CFD",
            Self::MutualFund => "FUND",
            Self::Bond => "BOND",
        }
    }

    /// Compact display badge for picker rows and descriptions.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stock => "STK",
            Self::Future => "FUT",
            Self::Index => "IND",
            Self::Forex => "FX",
            Self::Commodity => "CMDTY",
            Self::Crypto => "CRYPTO",
            Self::Cfd => "CFD",
            Self::MutualFund => "FUND",
            Self::Bond => "BOND",
        }
    }

    /// Parses a non-stock wire tag. `STK` is intentionally excluded because stock
    /// listings use the backward-compatible 4-part format without a tag.
    pub fn from_non_stock_tag(tag: &str) -> Option<Self> {
        match tag {
            "FUT" => Some(Self::Future),
            "IND" => Some(Self::Index),
            "CASH" => Some(Self::Forex),
            "CMDTY" => Some(Self::Commodity),
            "CRYPTO" => Some(Self::Crypto),
            "CFD" => Some(Self::Cfd),
            "FUND" => Some(Self::MutualFund),
            "BOND" => Some(Self::Bond),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listing<'a> {
    pub kind: Kind,
    pub ticker: &'a str,
    pub exchange: &'a str,
    pub currency: &'a str,
    pub con_id: i32,
}

fn is_cbot_grain(exchange: &str, ticker: &str) -> bool {
    exchange == "CBOT"
        && ["ZC", "ZW", "ZS", "ZM", "ZL", "ZO", "ZR", "KE"]
            .iter()
            .any(|root| ticker.starts_with(root))
}

impl<'a> Listing<'a> {
    /// Backward-compatible id constructor for stock listings.
    pub fn id(ticker: &str, exchange: &str, currency: &str, con_id: i32) -> Option<String> {
        Self::id_for(Kind::Stock, ticker, exchange, currency, con_id)
    }

    /// Builds a round-trippable contract id for any IBKR asset class.
    /// Stocks keep `TICKER@EXCHANGE.CCY.CONID`; non-stocks use
    /// `TICKER@EXCHANGE.CCY.<TAG>.CONID`.
    pub fn id_for(
        kind: Kind,
        ticker: &str,
        exchange: &str,
        currency: &str,
        con_id: i32,
    ) -> Option<String> {
        let id = if kind == Kind::Stock {
            format!("{ticker}@{exchange}.{currency}.{con_id}").to_uppercase()
        } else {
            format!("{ticker}@{exchange}.{currency}.{}.{con_id}", kind.tag()).to_uppercase()
        };
        parse(&id)?;
        Some(id)
    }

    /// Whether TWS historical bars must use `MIDPOINT` instead of `TRADES`.
    pub fn uses_midpoint(self) -> bool {
        matches!(
            self.kind,
            Kind::Forex | Kind::Commodity | Kind::Cfd | Kind::Bond
        )
    }

    /// Whether TWS historical bars must request `use_rth = false`.
    pub fn uses_extended_rth_off(self) -> bool {
        matches!(
            self.kind,
            Kind::Future | Kind::Forex | Kind::Commodity | Kind::Crypto
        )
    }

    /// Whether candles of this asset class carry meaningful traded volume.
    pub fn has_volume(self) -> bool {
        matches!(
            self.kind,
            Kind::Stock | Kind::Future | Kind::Crypto | Kind::MutualFund
        )
    }

    pub fn grid(self) -> Grid {
        match self.kind {
            Kind::Future => {
                if is_cbot_grain(self.exchange, self.ticker) {
                    Grid::Grains
                } else {
                    Grid::Globex
                }
            }
            Kind::Forex => Grid::Forex,
            Kind::Commodity => Grid::Globex,
            Kind::Crypto => Grid::Utc,
            Kind::Index => {
                if self.ticker == "VIX" {
                    Grid::CboeFull
                } else if self.currency == "USD" {
                    Grid::UsEquities
                } else {
                    self.exchange_grid()
                }
            }
            Kind::Stock | Kind::MutualFund | Kind::Cfd | Kind::Bond => self.exchange_grid(),
        }
    }

    fn exchange_grid(self) -> Grid {
        if self.currency == "CAD"
            && matches!(
                self.exchange,
                "TSE" | "VENTURE" | "TSX" | "TSXV" | "PURE" | "NEO" | "CSE"
            )
        {
            return Grid::Toronto;
        }
        match self.schedule().map(Schedule::clock) {
            Some(Clock::Zone(zone)) => Grid::Zoned(zone),
            Some(Clock::London | Clock::CentralEurope) => Grid::WeekdayUtc,
            // TWS already filters to the native session. Never discard foreign
            // bars using a New York clock or holiday calendar.
            _ => Grid::Utc,
        }
    }

    pub fn schedule(self) -> Option<&'static Schedule> {
        if matches!(
            self.kind,
            Kind::Future | Kind::Forex | Kind::Commodity | Kind::Crypto
        ) {
            return None;
        }
        // Prefer the contract's primary venue where exchanges in different
        // countries share quote currencies.
        match self.exchange {
            "KSE" | "KRX" | "KOSDAQ" | "KOSPI" => Some(&schedule::KOREA),
            "TSEJ" | "OSE.JPN" => Some(&schedule::JAPAN),
            "SEHK" | "SEHKNTL" | "SEHKSTAR" | "SEHKSZSE" if self.currency == "HKD" => {
                Some(&schedule::HONG_KONG)
            }
            "TWSE" | "TPEX" => Some(&schedule::TAIWAN),
            "SSE" | "SZSE" | "SEHKNTL" | "SEHKSTAR" | "SEHKSZSE" => Some(&schedule::CHINA),
            "SGX" => Some(&schedule::SINGAPORE),
            "NSE" | "BSE" if self.currency == "INR" => Some(&schedule::INDIA),
            "LSE" | "LSEETF" => Some(&schedule::LONDON),
            "IBIS" | "IBIS2" | "SBF" | "AEB" | "ENEXT.BE" | "BVME" | "BM" | "EBS" | "VSE" => {
                Some(&schedule::CENTRAL_EUROPE)
            }
            _ if self.currency == "KRW" => Some(&schedule::KOREA),
            _ => None,
        }
    }
}

/// The broker's market-qualified id is private to the data path. Display the ticker
/// and venue separately. Never turn a malformed qualifier into a different ticker.
pub fn parse(id: &str) -> Option<Listing<'_>> {
    let (ticker, details) = id.split_once('@')?;
    let (before_id, con_id_str) = details.rsplit_once('.')?;
    let (kind, rest) = if let Some((prefix, maybe_tag)) = before_id.rsplit_once('.')
        && let Some(kind) = Kind::from_non_stock_tag(maybe_tag)
    {
        (kind, prefix)
    } else {
        (Kind::Stock, before_id)
    };
    let (exchange, currency) = rest.rsplit_once('.')?;
    if ticker.is_empty()
        || ticker.len() > 72
        || ticker.contains('@')
        || ticker.trim() != ticker
        || ticker.chars().any(char::is_control)
        || exchange.is_empty()
        || exchange.len() > 32
        || !exchange.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        || currency.len() != 3
        || !currency.bytes().all(|b| b.is_ascii_uppercase())
        || con_id_str.is_empty()
        || !con_id_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let con_id = con_id_str.parse().ok()?;
    (con_id > 0).then_some(Listing {
        kind,
        ticker,
        exchange,
        currency,
        con_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DataSource, InstrumentId};
    #[test]
    fn alternate_listings_are_distinct_even_for_identical_tickers() {
        let src = DataSource::Ibkr;
        let id = Listing::id("000660", "KRX", "KRW", 123456).unwrap();
        assert_eq!(parse(&id).unwrap().ticker, "000660");
        assert_eq!(src.price_currency(&id), "KRW");
        assert_eq!(src.display_symbol(&id), "000660");
        assert!(!src.is_us_stock(&id));
        assert!(!src.has_extended_hours(&id));
        assert_ne!(src.market_grid(&id), Grid::UsEquities);
        let other = Listing::id("000660", "OTHER", "USD", 654321).unwrap();
        assert_ne!(InstrumentId::new(src, &id), InstrumentId::new(src, &other));
        assert!(src.is_us_stock("BRK.B"));
        assert!(parse("AAPL@MEXI.MXN.0").is_none());
        assert!(parse("AAPL@MEXI.MXN.13.0").is_none());
        assert!(parse("AAPL@MEXI..MXN.13").is_none());
        assert!(parse("AAPL\n@MEXI.MXN.13").is_none());
        let belgium = Listing::id("ABI", "ENEXT.BE", "EUR", 45678).unwrap();
        assert_eq!(parse(&belgium).unwrap().exchange, "ENEXT.BE");
        assert_eq!(parse(&belgium).unwrap().kind, Kind::Stock);

        // Non-stock contract ids round-trip cleanly with their kind tag and rules.
        for (kind, ticker, exchange, currency, con_id, grid, midpoint, ext_rth_off, volume) in [
            (
                Kind::Future,
                "MESM6",
                "CME",
                "USD",
                711280073,
                Grid::Globex,
                false,
                true,
                true,
            ),
            (
                Kind::Future,
                "ZCH7",
                "CBOT",
                "USD",
                711280074,
                Grid::Grains,
                false,
                true,
                true,
            ),
            (
                Kind::Index,
                "SPX",
                "CBOE",
                "USD",
                416904,
                Grid::UsEquities,
                false,
                false,
                false,
            ),
            (
                Kind::Index,
                "VIX",
                "CBOE",
                "USD",
                13455763,
                Grid::CboeFull,
                false,
                false,
                false,
            ),
            (
                Kind::Forex,
                "EUR.USD",
                "IDEALPRO",
                "USD",
                12087792,
                Grid::Forex,
                true,
                true,
                false,
            ),
            (
                Kind::Commodity,
                "XAUUSD",
                "SMART",
                "USD",
                69067924,
                Grid::Globex,
                true,
                true,
                false,
            ),
            (
                Kind::Crypto,
                "BTC",
                "PAXOS",
                "USD",
                479624278,
                Grid::Utc,
                false,
                true,
                true,
            ),
            (
                Kind::Cfd,
                "IBUS500",
                "SMART",
                "USD",
                111767879,
                Grid::Utc,
                true,
                false,
                false,
            ),
            (
                Kind::MutualFund,
                "VFINX",
                "FUNDSERV",
                "USD",
                12345,
                Grid::Utc,
                false,
                false,
                true,
            ),
            (
                Kind::Bond,
                "912810RN0",
                "SMART",
                "USD",
                98765,
                Grid::Utc,
                true,
                false,
                false,
            ),
        ] {
            let id = Listing::id_for(kind, ticker, exchange, currency, con_id).unwrap();
            let parsed = parse(&id).unwrap();
            assert_eq!(parsed.kind, kind, "{id}");
            assert_eq!(parsed.ticker, ticker, "{id}");
            assert_eq!(parsed.exchange, exchange, "{id}");
            assert_eq!(parsed.currency, currency, "{id}");
            assert_eq!(parsed.con_id, con_id, "{id}");
            assert_eq!(parsed.grid(), grid, "{id}");
            assert_eq!(parsed.uses_midpoint(), midpoint, "{id}");
            assert_eq!(parsed.uses_extended_rth_off(), ext_rth_off, "{id}");
            assert_eq!(parsed.has_volume(), volume, "{id}");
        }
        for (broker, public) in [
            ("000660@KRX.KRW.123456", "000660.KS"),
            ("7203@TSEJ.JPY.123456", "7203.T"),
            ("700@SEHK.HKD.123456", "0700.HK"),
            ("RELIANCE@NSE.INR.123456", "RELIANCE.NS"),
            ("2330@TWSE.TWD.123456", "2330.TW"),
            ("600519@SEHKNTL.CNH.123456", "600519.SS"),
            ("BMW@IBIS.EUR.123456", "BMW.DE"),
        ] {
            let broker = parse(broker).unwrap();
            let public = super::super::yahoo_listing::find(public).unwrap();
            assert_eq!(broker.grid(), public.grid);
            assert_eq!(broker.schedule(), public.schedule);
        }
    }
}
