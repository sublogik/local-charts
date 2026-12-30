//! A ticker is display text. Resolve the listing from the provider's qualified instrument,
//! never from another row that happens to spell its ticker the same way.

use super::{DataSource, SearchResult};
use crate::i18n::tr_c;
use local_charts_market_core::market::{ibkr_listing, yahoo_listing};

pub(super) fn venue(hit: &SearchResult) -> Option<&str> {
    let symbol = &hit.full_symbol;
    match hit.source {
        DataSource::Ibkr => Some(ibkr_listing::parse(symbol)?.exchange),
        DataSource::Yahoo => yahoo_listing::find(symbol)?.exchange.or_else(|| {
            // Yahoo has a few qualified European suffixes without an exchange caption.
            match symbol.rsplit_once('.')?.1.to_ascii_uppercase().as_str() {
                "PA" => Some("Euronext Paris"),
                "AS" => Some("Euronext Amsterdam"),
                "BR" => Some("Euronext Brussels"),
                _ => None,
            }
        }),
        DataSource::Moex => Some("MOEX"),
        _ => None,
    }
}

pub(super) fn market(hit: &SearchResult) -> Option<(&'static str, &'static str)> {
    Some(match venue(hit) {
        Some("NYSE" | "NASDAQ" | "ARCA" | "NYSEARCA" | "AMEX" | "ISLAND" | "BATS") => {
            ("US", tr_c!("country", "United States"))
        }
        Some("TSE") if hit.source == DataSource::Yahoo => ("JP", tr_c!("country", "Japan")),
        Some("TSX" | "TSE" | "VENTURE" | "TSXV" | "CSE" | "PURE" | "NEO") => {
            ("CA", tr_c!("country", "Canada"))
        }
        Some("XETR" | "XETRA" | "IBIS" | "IBIS2" | "FWB" | "FWB2") => {
            ("DE", tr_c!("country", "Germany"))
        }
        Some("SBF" | "Euronext Paris") => ("FR", tr_c!("country", "France")),
        Some("LSE" | "LSEETF") => ("GB", tr_c!("country", "United Kingdom")),
        Some("KSE" | "KRX" | "KOSDAQ" | "KOSPI") => ("KR", tr_c!("country", "South Korea")),
        Some("TSEJ" | "OSE.JPN" | "TYO") => ("JP", tr_c!("country", "Japan")),
        Some("SEHK" | "HKEX") => ("HK", tr_c!("country", "Hong Kong")),
        Some("AEB" | "Euronext Amsterdam") => ("NL", tr_c!("country", "Netherlands")),
        Some("ENEXT.BE" | "Euronext Brussels") => ("BE", tr_c!("country", "Belgium")),
        Some("SSE" | "SZSE") => ("CN", tr_c!("country", "China")),
        Some("NSE" | "BSE") => ("IN", tr_c!("country", "India")),
        Some("SGX") => ("SG", tr_c!("country", "Singapore")),
        Some("BME" | "BM") => ("ES", tr_c!("country", "Spain")),
        Some("MIL" | "BVME") => ("IT", tr_c!("country", "Italy")),
        Some("VIE" | "VSE") => ("AT", tr_c!("country", "Austria")),
        Some("TWSE" | "TPEX") => ("TW", tr_c!("country", "Taiwan")),
        Some("ASX") => ("AU", tr_c!("country", "Australia")),
        Some("SIX" | "EBS") => ("CH", tr_c!("country", "Switzerland")),
        Some("MOEX") => ("RU", tr_c!("country", "Russia")),
        Some("TADAWUL") => ("SA", tr_c!("country", "Saudi Arabia")),
        Some("BVC") => ("CO", ""),
        None if hit.source == DataSource::Vci => ("VN", tr_c!("country", "Vietnam")),
        None if (hit.source == DataSource::Alpaca
            || hit.source == DataSource::Yahoo && !hit.full_symbol.contains('.'))
            && hit.source.is_us_stock(&hit.full_symbol) =>
        {
            ("US", tr_c!("country", "United States"))
        }
        _ => return None,
    })
}

pub(super) fn same_ticker(hit: &SearchResult, query: &str) -> bool {
    if !hit.source.is_stock(&hit.full_symbol) {
        return false;
    }
    let ticker = hit.ticker();
    if ticker.eq_ignore_ascii_case(query) {
        return true;
    }
    hit.source == DataSource::Yahoo
        && yahoo_listing::find(&hit.full_symbol).is_some()
        && hit
            .full_symbol
            .rsplit_once('.')
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case(query))
}
