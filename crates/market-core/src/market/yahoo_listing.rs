//! Stocks and ETFs outside the US, identified by their Yahoo Finance suffix.
//! Each listing names its price unit, candle grid, regular schedule and trading date.
//! Session grids handle US and Canadian holidays. Asian markets use exchange-local
//! days. In Europe, convert local dates to UTC dates before grouping days and weeks.

use crate::market::bucket::{BOGOTA_ZONE, Grid, RIYADH_ZONE};
use crate::market::schedule::{self, Clock, Schedule};

/// Which days a listing's session statistics count, and so what a screen says of them. Every
/// row names one, so a new market cannot take another's words by default.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionDays {
    /// The exchange's trading date, on Central European hours.
    CentralEurope,
    /// The trading date carried by the listing's own grid.
    Listing,
    /// The regular session in Toronto.
    Toronto,
    /// The Saudi Exchange's trading date.
    Riyadh,
    /// The Colombian exchange's trading date.
    Bogota,
}

/// A supported listing outside the US, read from its symbol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Listing {
    /// What its prices are in.
    pub currency: &'static str,
    /// The exchange as TradingView names it, where the app knows it.
    pub exchange: Option<&'static str>,
    /// Where its days, weeks and intraday buckets are cut.
    pub grid: Grid,
    /// When its exchange trades; `None` where the grid's session says that.
    pub schedule: Option<&'static Schedule>,
    /// Whether Yahoo stamps one more price at the moment a session shuts, with no volume.
    pub closing_print: bool,
    /// What a day of it is in session statistics.
    pub days: SessionDays,
}

const EUROPE: Listing = Listing {
    currency: "EUR",
    exchange: None,
    grid: Grid::WeekdayUtc,
    schedule: Some(&schedule::CENTRAL_EUROPE),
    closing_print: false,
    days: SessionDays::CentralEurope,
};

const SWITZERLAND: Listing = Listing {
    currency: "CHF",
    ..EUROPE
};

const TSX: Listing = Listing {
    currency: "CAD",
    exchange: Some("TSX"),
    grid: Grid::Toronto,
    schedule: None,
    closing_print: false,
    days: SessionDays::Toronto,
};

const TSX_VENTURE: Listing = Listing {
    exchange: Some("TSXV"),
    ..TSX
};

const TADAWUL: Listing = Listing {
    currency: "SAR",
    exchange: Some("TADAWUL"),
    grid: Grid::Zoned(&RIYADH_ZONE),
    schedule: Some(&schedule::TADAWUL),
    closing_print: true,
    days: SessionDays::Riyadh,
};

const BVC: Listing = Listing {
    currency: "COP",
    exchange: Some("BVC"),
    grid: Grid::Zoned(&BOGOTA_ZONE),
    schedule: Some(&schedule::BVC),
    closing_print: false,
    days: SessionDays::Bogota,
};

const fn asia(
    exchange: &'static str,
    currency: &'static str,
    schedule: &'static Schedule,
) -> Listing {
    let Clock::Zone(zone) = schedule.clock() else {
        panic!("local clock required")
    };
    Listing {
        currency,
        exchange: Some(exchange),
        grid: Grid::Zoned(zone),
        schedule: Some(schedule),
        closing_print: true,
        days: SessionDays::Listing,
    }
}

/// Suffixes must be unambiguous. In London, GBp means pence. GBP funds must
/// not be presented on a pence scale even though the codes differ only in case.
const LISTINGS: &[(&str, Listing)] = &[
    ("KS", asia("KRX", "KRW", &schedule::KOREA)),
    ("KQ", asia("KOSDAQ", "KRW", &schedule::KOREA)),
    ("T", asia("TSE", "JPY", &schedule::JAPAN)),
    ("HK", asia("HKEX", "HKD", &schedule::HONG_KONG)),
    ("TW", asia("TWSE", "TWD", &schedule::TAIWAN)),
    ("TWO", asia("TPEX", "TWD", &schedule::TAIWAN)),
    ("SS", asia("SSE", "CNY", &schedule::CHINA)),
    ("SZ", asia("SZSE", "CNY", &schedule::CHINA)),
    ("SI", asia("SGX", "SGD", &schedule::SINGAPORE)),
    ("NS", asia("NSE", "INR", &schedule::INDIA)),
    ("BO", asia("BSE", "INR", &schedule::INDIA)),
    (
        "L",
        Listing {
            exchange: Some("LSE"),
            currency: "GBp",
            schedule: Some(&schedule::LONDON),
            days: SessionDays::Listing,
            ..EUROPE
        },
    ),
    ("PA", EUROPE),
    (
        "DE",
        Listing {
            exchange: Some("XETR"),
            ..EUROPE
        },
    ),
    ("AS", EUROPE),
    (
        "MI",
        Listing {
            exchange: Some("MIL"),
            ..EUROPE
        },
    ),
    (
        "MC",
        Listing {
            exchange: Some("BME"),
            ..EUROPE
        },
    ),
    ("BR", EUROPE),
    (
        "VI",
        Listing {
            exchange: Some("VIE"),
            ..EUROPE
        },
    ),
    (
        "SW",
        Listing {
            exchange: Some("SIX"),
            ..SWITZERLAND
        },
    ),
    ("TO", TSX),
    ("V", TSX_VENTURE),
    (
        "CN",
        Listing {
            exchange: Some("CSE"),
            ..TSX
        },
    ),
    (
        "NE",
        Listing {
            exchange: Some("NEO"),
            ..TSX
        },
    ),
    ("SR", TADAWUL),
    ("CL", BVC),
];

/// The suffix Yahoo writes after a ticker of `exchange`, an exchange as TradingView names it.
pub fn suffix_of(exchange: &str) -> Option<&'static str> {
    let exchange = exchange.trim();
    LISTINGS
        .iter()
        .find(|(_, listing)| {
            listing
                .exchange
                .is_some_and(|name| name.eq_ignore_ascii_case(exchange))
        })
        .map(|(suffix, _)| *suffix)
}

/// The listing `symbol`'s suffix names; `None` for a US symbol, an unsupported suffix and no
/// ticker before the suffix.
pub fn find(symbol: &str) -> Option<Listing> {
    let (ticker, suffix) = symbol.rsplit_once('.')?;
    if !is_ticker(ticker) {
        return None;
    }
    let (_, mut listing) = *LISTINGS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(suffix))?;
    // A Toronto listing is in Canadian dollars, except the US dollar units, `DLR-U.TO`.
    if listing.grid == Grid::Toronto && ticker.to_ascii_uppercase().ends_with("-U") {
        listing.currency = "USD";
    }
    Some(listing)
}

/// Whether `text` is shaped like a ticker of these exchanges: letters and digits (`3USL`), with a
/// hyphen before a class, unit or series (`AP-UN`, `ENB-PF-A`).
fn is_ticker(text: &str) -> bool {
    text.len() <= 20
        && text
            .split('-')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Quote currency for a supported listing outside the US.
pub fn currency(symbol: &str) -> Option<&'static str> {
    find(symbol).map(|listing| listing.currency)
}

/// The UTC midnight of the local trading date to which a European listing's daily candle belongs:
/// Yahoo stamps it at its local midnight. `None` for any other symbol.
pub fn day_open_ms(symbol: &str, stamp_ms: i64) -> Option<i64> {
    let listing = find(symbol).filter(|listing| listing.grid == Grid::WeekdayUtc)?;
    let clock = listing.schedule?.clock();
    Some(clock.local_ms(stamp_ms).div_euclid(DAY_MS) * DAY_MS)
}

const DAY_MS: i64 = 86_400_000;

#[cfg(test)]
mod tests {
    use super::{BOGOTA_ZONE, Grid, RIYADH_ZONE, currency, schedule};

    const DAY_MS: i64 = 86_400_000;
    const HOUR_MS: i64 = 3_600_000;

    #[test]
    fn maps_yahoo_exchange_suffixes_to_quote_currencies() {
        for (symbol, expected) in [
            ("DCAM.PA", "EUR"),
            ("VUSA.AS", "EUR"),
            ("SPY.SW", "CHF"),
            ("ECOPETROL.CL", "COP"),
            ("000660.KS", "KRW"),
            ("247540.KQ", "KRW"),
            ("0700.HK", "HKD"),
            ("2330.TW", "TWD"),
            ("6488.TWO", "TWD"),
            ("7203.T", "JPY"),
            ("600519.SS", "CNY"),
            ("000001.SZ", "CNY"),
            ("D05.SI", "SGD"),
            ("RELIANCE.NS", "INR"),
            ("RELIANCE.BO", "INR"),
            ("VOD.L", "GBp"),
            ("GTII.CN", "CAD"),
        ] {
            assert_eq!(currency(symbol), Some(expected), "{symbol}");
        }
        assert_eq!(currency("SPY"), None);
        assert_eq!(currency("EWJ.XX"), None);
    }

    #[test]
    fn local_dates_breaks_and_fractional_offsets_follow_the_listing() {
        let monday = crate::calendar::days_from_civil(2026, 7, 6) * DAY_MS;
        let korea = super::find("000660.KS").unwrap();
        let session = korea.schedule.unwrap();
        assert!(!session.is_open(monday - 1));
        assert!(session.is_open(monday));
        assert!(session.is_open(monday + 6 * HOUR_MS));
        assert!(!session.is_open(monday + 7 * HOUR_MS));
        assert!(!session.is_open(monday - DAY_MS));
        assert_eq!(korea.grid.dated_ms(monday - 9 * HOUR_MS), monday);
        let hk = super::find("0700.HK").unwrap().schedule.unwrap();
        assert!(hk.is_open(monday + 2 * HOUR_MS));
        assert!(!hk.is_open(monday + 4 * HOUR_MS));
        assert!(hk.is_open(monday + 5 * HOUR_MS));
        let nse = super::find("RELIANCE.NS").unwrap().schedule.unwrap();
        let open = monday + 225 * 60_000;
        assert!(!nse.is_open(open - 1));
        assert!(nse.is_open(open));
        assert_eq!(super::day_open_ms("VOD.L", monday - HOUR_MS), Some(monday));
        assert_eq!(
            super::day_open_ms("VOD.L", monday - HOUR_MS - 1),
            Some(monday - DAY_MS)
        );
    }

    #[test]
    fn a_colombian_suffix_names_the_exchange_its_currency_and_hours() {
        use super::{find, suffix_of};
        let listing = find("ECOPETROL.CL").expect("Ecopetrol");
        assert_eq!(listing.exchange, Some("BVC"));
        assert_eq!(listing.currency, "COP");
        assert_eq!(listing.grid, Grid::Zoned(&BOGOTA_ZONE));
        assert_eq!(listing.schedule, Some(&schedule::BVC));
        assert_eq!(currency("ecopetrol.cl"), Some("COP"));
        assert_eq!(suffix_of("bvc"), Some("CL"));
    }

    #[test]
    fn a_toronto_suffix_names_its_exchange_and_currency() {
        use super::{find, suffix_of};
        for (symbol, exchange, currency) in [
            ("RY.TO", "TSX", "CAD"),
            ("ry.to", "TSX", "CAD"),
            ("AP-UN.TO", "TSX", "CAD"),
            ("DEF.V", "TSXV", "CAD"),
            ("DLR-U.TO", "TSX", "USD"),
        ] {
            let listing = find(symbol).expect(symbol);
            assert_eq!(listing.grid, Grid::Toronto, "{symbol}");
            assert_eq!(listing.schedule, None, "{symbol}");
            assert_eq!(listing.exchange, Some(exchange), "{symbol}");
            assert_eq!(listing.currency, currency, "{symbol}");
        }
        assert_eq!(suffix_of("tsx"), Some("TO"));
        assert_eq!(suffix_of("TSXV"), Some("V"));
        assert_eq!(suffix_of("NYSE"), None);
    }

    #[test]
    fn a_saudi_suffix_names_the_exchange_its_clock_and_its_hours() {
        use super::{find, suffix_of};
        let listing = find("2222.SR").expect("Aramco");
        assert_eq!(listing.exchange, Some("TADAWUL"));
        assert_eq!(listing.currency, "SAR");
        assert_eq!(listing.grid, Grid::Zoned(&RIYADH_ZONE));
        assert_eq!(listing.schedule, Some(&schedule::TADAWUL));
        assert!(listing.closing_print);
        assert_eq!(currency("1120.sr"), Some("SAR"));
        assert_eq!(suffix_of("tadawul"), Some("SR"));
        assert_eq!(find("2222"), None);
    }

    /// A row with no schedule of its own has its hours from its grid, which only a US or
    /// Toronto session grid has: on any other it would never read as shut.
    #[test]
    fn a_listing_without_a_schedule_is_on_a_session_grid() {
        for (suffix, listing) in super::LISTINGS {
            assert!(
                listing.schedule.is_some() || listing.grid.is_us_session(),
                "{suffix}"
            );
        }
    }

    #[test]
    fn a_suffix_without_a_ticker_names_no_listing() {
        use super::find;
        for symbol in ["3USL.MI", "ENB-PF-A.TO"] {
            assert!(find(symbol).is_some(), "{symbol}");
        }
        for symbol in [".TO", "-.TO", "RY-.TO", "A B.TO", "RY.TO.TO", "TO"] {
            assert_eq!(find(symbol), None, "{symbol}");
        }
    }

    #[test]
    fn a_daily_stamp_around_the_clock_changes_keeps_its_trading_date() {
        let day = crate::calendar::days_from_civil;
        // Monday 30 March 2026, the day after summer time began: local midnight is 22:00 UTC the
        // evening before, and the exchange's open 07:00 UTC.
        for stamp in [
            day(2026, 3, 30) * DAY_MS - 2 * HOUR_MS,
            day(2026, 3, 30) * DAY_MS + 7 * HOUR_MS,
        ] {
            assert_eq!(
                super::day_open_ms("DCAM.PA", stamp),
                Some(day(2026, 3, 30) * DAY_MS)
            );
        }
        // Friday 23 October, still summer time, and Monday 26 October, the day after it ended.
        assert_eq!(
            super::day_open_ms("DCAM.PA", day(2026, 10, 23) * DAY_MS - 2 * HOUR_MS),
            Some(day(2026, 10, 23) * DAY_MS)
        );
        assert_eq!(
            super::day_open_ms("DCAM.PA", day(2026, 10, 26) * DAY_MS - HOUR_MS),
            Some(day(2026, 10, 26) * DAY_MS)
        );
    }

    #[test]
    fn maps_a_daily_stamp_to_the_central_european_trading_date_across_dst() {
        let day = crate::calendar::days_from_civil;
        assert_eq!(
            super::day_open_ms("DCAM.PA", day(2026, 1, 5) * DAY_MS - HOUR_MS),
            Some(day(2026, 1, 5) * DAY_MS)
        );
        assert_eq!(
            super::day_open_ms("DCAM.PA", day(2026, 7, 6) * DAY_MS - 2 * HOUR_MS),
            Some(day(2026, 7, 6) * DAY_MS)
        );
    }
}
