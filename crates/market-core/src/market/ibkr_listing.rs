//! Broker contract identity for stocks outside the original US SMART universe.
//! Keep old US symbols intact. An alternate listing must round-trip through every
//! chart, cache key, watchlist and quote request without guessing its currency.
use super::bucket::Grid;
use super::schedule::{self, Clock, Schedule};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listing<'a> {
    pub ticker: &'a str,
    pub exchange: &'a str,
    pub currency: &'a str,
    pub con_id: i32,
}

impl<'a> Listing<'a> {
    pub fn id(ticker: &str, exchange: &str, currency: &str, con_id: i32) -> Option<String> {
        let id = format!("{ticker}@{exchange}.{currency}.{con_id}").to_uppercase();
        parse(&id)?;
        Some(id)
    }
    pub fn grid(self) -> Grid {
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
    let (rest, id) = details.rsplit_once('.')?;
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
        || !id.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let con_id = id.parse().ok()?;
    (con_id > 0).then_some(Listing {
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
