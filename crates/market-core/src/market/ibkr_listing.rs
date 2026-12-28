//! Broker contract identity for stocks outside the original US SMART universe
//! and all non-stock chartable IBKR contracts (futures, indices, forex, commodities,
//! crypto, CFDs, mutual funds, bonds).
//! Keep old US stock symbols and 4-part non-US stock ids intact so existing charts,
//! cache keys, watchlists and quote requests round-trip unchanged.
use super::bucket::Grid;
use super::schedule::{self, Clock, Schedule};

/// Built-in IBKR family shortcuts. Other roots can be resolved from the
/// exchange and currency the broker returns at lookup time.
pub const FUTURE_ROOTS: &[(&str, &str, &str)] = &[
    ("MES", "CME", "USD"),
    ("ES", "CME", "USD"),
    ("MNQ", "CME", "USD"),
    ("NQ", "CME", "USD"),
    ("MYM", "CBOT", "USD"),
    ("YM", "CBOT", "USD"),
    ("M2K", "CME", "USD"),
    ("RTY", "CME", "USD"),
    ("MGC", "COMEX", "USD"),
    ("GC", "COMEX", "USD"),
    ("SIL", "COMEX", "USD"),
    ("SI", "COMEX", "USD"),
    ("HG", "COMEX", "USD"),
    ("MCL", "NYMEX", "USD"),
    ("CL", "NYMEX", "USD"),
    ("NG", "NYMEX", "USD"),
    ("RB", "NYMEX", "USD"),
    ("HO", "NYMEX", "USD"),
    ("ZB", "CBOT", "USD"),
    ("ZN", "CBOT", "USD"),
    ("ZF", "CBOT", "USD"),
    ("ZT", "CBOT", "USD"),
    ("ZC", "CBOT", "USD"),
    ("ZW", "CBOT", "USD"),
    ("ZS", "CBOT", "USD"),
    ("6E", "CME", "USD"),
    ("6J", "CME", "USD"),
    ("6B", "CME", "USD"),
    ("6C", "CME", "USD"),
    ("6A", "CME", "USD"),
    ("6S", "CME", "USD"),
    ("M6E", "CME", "USD"),
    ("MBT", "CME", "USD"),
    ("MET", "CME", "USD"),
    ("VX", "CFE", "USD"),
    ("VXM", "CFE", "USD"),
    ("DAX", "EUREX", "EUR"),
    ("ESTX50", "EUREX", "EUR"),
    ("NKD", "CME", "USD"),
];

/// A futures search result's broker-provided dates. The delivery month can
/// differ from the last trading month. Neither date is inferred from a ticker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FutureExpiry {
    pub root: String,
    /// Delivery month (YYYYMM), when supplied.
    pub month: Option<u32>,
    /// Actual expiry (YYYYMMDD), when supplied.
    pub expiry: Option<u32>,
    /// A historical series, distinct from the dated contract it follows.
    pub continuous: bool,
}

/// A root or a specific delivery month. The year width matters for a ticker
/// such as MESH7 versus MESH27 and MESH2027.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FutureQuery<'a> {
    pub root: &'a str,
    pub exchange: &'a str,
    pub currency: &'a str,
    pub month: Option<u8>,
    pub year: Option<u16>,
    year_digits: u8,
}

impl FutureQuery<'_> {
    /// Match delivery, not the last trading date. For crude oil those dates
    /// commonly fall in different months.
    pub fn matches_delivery(self, yyyymm: u32) -> bool {
        match (self.month, self.year) {
            (Some(month), Some(year)) => {
                yyyymm % 100 == u32::from(month)
                    && (yyyymm / 100) % 10u32.pow(u32::from(self.year_digits)) == u32::from(year)
            }
            _ => true,
        }
    }

    /// Match a broker row in this venue, including replies which supply a
    /// last trading date and a local symbol but omit the delivery month.
    pub fn matches_listing(self, ticker: &str, details: &FutureExpiry) -> bool {
        if !self.root.eq_ignore_ascii_case(&details.root) {
            return false;
        }
        let Some(month) = self.month else {
            return true;
        };
        if details.continuous {
            return false;
        }
        if let Some(delivery) = details.month {
            return self.matches_delivery(delivery);
        }
        let Some(local) = future_query_for(ticker, self.root, self.exchange, self.currency) else {
            return false;
        };
        if local.month != self.month {
            return false;
        }
        if let Some(expiry) = details.expiry {
            // January delivery may stop trading during the previous December.
            let year = expiry / 10000;
            return [year, year + 1].into_iter().any(|year| {
                let delivery = year * 100 + u32::from(month);
                self.matches_delivery(delivery) && local.matches_delivery(delivery)
            });
        }
        if local.year_digits == 4
            && let Some(year) = local.year
        {
            return self.matches_delivery(u32::from(year) * 100 + u32::from(month));
        }
        // No broker date to disambiguate a short code. Require that exact code.
        local == self
    }
}

/// The IBKR lookup, symbol picker and order sizing must agree on what is
/// a root, a dated contract or a share that merely starts with a root.
pub fn future_query(raw: &str) -> Option<FutureQuery<'static>> {
    FUTURE_ROOTS
        .iter()
        .find_map(|&(root, exchange, currency)| future_query_for(raw, root, exchange, currency))
}

/// The same parsing for a family discovered by IBKR instead of a shortcut.
/// Match a full root only. The root can contain digits, as in M2K or 6E.
pub fn future_query_for<'a>(
    raw: &str,
    root: &'a str,
    exchange: &'a str,
    currency: &'a str,
) -> Option<FutureQuery<'a>> {
    let trimmed = raw.trim();
    let code = trimmed.strip_prefix('/').unwrap_or(trimmed).trim();
    let code = code.strip_suffix("1!").unwrap_or(code).trim();
    if root.is_empty() || !code.get(..root.len())?.eq_ignore_ascii_case(root) {
        return None;
    }
    let suffix = &code[root.len()..];
    let mut query = FutureQuery {
        root,
        exchange,
        currency,
        month: None,
        year: None,
        year_digits: 0,
    };
    if suffix.is_empty() {
        return Some(query);
    }
    let (&month, year) = suffix.as_bytes().split_first()?;
    if !matches!(year.len(), 1 | 2 | 4) || !year.iter().all(u8::is_ascii_digit) {
        return None;
    }
    query.month = Some(
        (b"FGHJKMNQUVXZ"
            .iter()
            .position(|m| *m == month.to_ascii_uppercase())?
            + 1) as u8,
    );
    query.year = Some(suffix[1..].parse().ok()?);
    query.year_digits = year.len() as u8;
    Some(query)
}

/// A single symbol we can ask the broker to qualify as a future.
/// A company name, stock number or formula should never lead to a broad
/// futures request. Only the broker's response can establish its venue.
pub fn possible_root(raw: &str) -> Option<&str> {
    let text = raw.trim();
    let code = text.strip_prefix('/').unwrap_or(text).trim();
    let code = code.strip_suffix("1!").unwrap_or(code).trim();
    let root = if let Some(query) = future_query(code) {
        query.root
    } else {
        dated_root(code).unwrap_or(code)
    };
    (root.len() <= 12
        && root.bytes().all(|c| c.is_ascii_alphanumeric())
        && root.bytes().any(|c| c.is_ascii_alphabetic()))
    .then_some(root)
}

/// A possible root for a fully typed dated future. It only becomes a family
/// after the broker identifies that root as a future on a specific exchange.
pub fn dated_root(raw: &str) -> Option<&str> {
    let stem = raw.trim_end_matches(|c: char| c.is_ascii_digit());
    let root = stem.get(..stem.len().checked_sub(1)?)?;
    future_query_for(raw, root, "", "")?.month.map(|_| root)
}

/// Asset class carried by an IBKR contract id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Stock,
    Future,
    ContinuousFuture,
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
            Self::ContinuousFuture => "CONTFUT",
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
            Self::ContinuousFuture => "CONTFUT",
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
            "CONTFUT" => Some(Self::ContinuousFuture),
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
            Kind::Future | Kind::ContinuousFuture | Kind::Forex | Kind::Commodity | Kind::Crypto
        )
    }

    /// Whether candles of this asset class carry meaningful traded volume.
    pub fn has_volume(self) -> bool {
        matches!(
            self.kind,
            Kind::Stock | Kind::Future | Kind::ContinuousFuture | Kind::Crypto | Kind::MutualFund
        )
    }

    pub fn grid(self) -> Grid {
        match self.kind {
            Kind::Future | Kind::ContinuousFuture => {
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
            Kind::Future | Kind::ContinuousFuture | Kind::Forex | Kind::Commodity | Kind::Crypto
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
    fn broker_futures_month_aliases_are_unambiguous_and_continuous_is_history_only() {
        assert_eq!(possible_root("/M2K"), Some("M2K"));
        assert_eq!(possible_root("FDXSH2027"), Some("FDXS"));
        assert_eq!(possible_root("/QQS1!"), Some("QQS"));
        for other in ["", "/", "000660", "MICRO E-MINI", "AAPL/SPY", "EUR.USD"] {
            assert!(possible_root(other).is_none(), "{other}");
        }
        for alias in ["MES", "/mes", "MES1!"] {
            assert_eq!(future_query(alias).unwrap().month, None);
        }
        for alias in ["MESH7", "/MESH27", "mesh2027"] {
            let request = future_query(alias).unwrap();
            assert_eq!(request.root, "MES");
            assert_eq!(request.exchange, "CME");
            assert!(request.matches_delivery(202703));
            assert!(!request.matches_delivery(202706));
            assert!(!request.matches_delivery(202803));
        }
        for share in ["MESS", "ESPN", "MESH", "MESB7", "MESH202", "GOLD"] {
            assert!(future_query(share).is_none(), "{share}");
        }
        let dates = FutureExpiry {
            root: "MES".to_owned(),
            month: None,
            expiry: Some(20270319),
            continuous: false,
        };
        let request = future_query("MESH2027").unwrap();
        assert!(request.matches_listing("MESH7", &dates));
        assert!(!request.matches_listing("MESM7", &dates));
        assert!(
            !future_query("MESH2037")
                .unwrap()
                .matches_listing("MESH7", &dates)
        );
        assert!(!request.matches_listing(
            "MESH7",
            &FutureExpiry {
                continuous: true,
                ..dates.clone()
            }
        ));
        assert!(!request.matches_listing(
            "MESH7",
            &FutureExpiry {
                expiry: None,
                ..dates
            }
        ));
        let continuous = Listing::id_for(Kind::ContinuousFuture, "MES", "CME", "USD", 123).unwrap();
        assert_eq!(parse(&continuous).unwrap().kind, Kind::ContinuousFuture);
        assert!(!DataSource::Ibkr.has_tradable_price_of(&continuous));
        assert!(!DataSource::Ibkr.streams_symbol(&continuous));
        assert!(!DataSource::Ibkr.simulates_orders(&continuous));
        assert_eq!(DataSource::Ibkr.market_grid(&continuous), Grid::Globex);
    }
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
