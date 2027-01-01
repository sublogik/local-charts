//! Option chains: `v7/finance/options/{symbol}?date=` answers
//! `{"optionChain":{"result":[{"underlyingSymbol","expirationDates","quote",
//! "options":[{"expirationDate","calls","puts"}]}]}}`, one expiry at a time (the soonest without
//! `date`). A date is the UTC midnight of the expiry, in seconds. Any figure of a contract may be
//! left out. Sent with the cookie and crumb from the first request. Wire format adapted from yfinance-rs (MIT), see `NOTICE.md`.

use super::Yahoo;
use super::auth::Auth;
use super::wire::{
    CHART_STATUSES, OPTIONS_URL, api_error, is_symbol, is_us_stock, path_segment,
};
use crate::error::{ErrorKind, ProviderError};
use crate::venue::options::{OptionChain, OptionChains, OptionQuote};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::option;
use serde::Deserialize;
use serde_json::Value;

const DAY_S: i64 = 86_400;

impl OptionChains for Yahoo {
    fn fetch_option_chain(
        &self,
        underlying: &str,
        expiry: Option<i64>,
    ) -> Result<OptionChain, ProviderError> {
        let underlying = underlying.trim().to_uppercase();
        if !is_symbol(&underlying) {
            return Err(unknown());
        }
        let mut url = format!("{OPTIONS_URL}/{}", path_segment(&underlying));
        if let Some(day) = expiry {
            url.push_str(&format!("?date={}", day * DAY_S));
        }
        let body = self.send(&url, Auth::Session, CHART_STATUSES)?;
        parse(&body)
    }
}

fn unknown() -> ProviderError {
    ProviderError::new(DataSource::Yahoo, ErrorKind::UnknownSymbol)
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "optionChain")]
    option_chain: Option<ChainBody>,
}

/// Deserializes a JSON array or explicit `null` as a `Vec<T>` (empty when `null` or absent).
fn de_vec_or_null<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Deserializes an array of optional `i64` timestamps, skipping `null` items and treating
/// explicit `null` array as empty (matching prior `Value::as_i64` filtering).
fn de_i64_vec_or_null<'de, D>(deserializer: D) -> Result<Vec<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<Vec<Option<Value>>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(raw
        .into_iter()
        .filter_map(|item| item.and_then(|v| v.as_i64()))
        .collect())
}

/// Lenient optional `u64` matching prior `Value::as_u64()`: accepts non-negative integers and
/// silently yields `None` for `null`, negative numbers (`-1`), floats (`100.0`), or strings.
fn de_opt_u64_lenient<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct LenientU64;
    impl<'de> serde::de::Visitor<'de> for LenientU64 {
        type Value = Option<u64>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("optional non-negative integer")
        }
        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
            Ok(u64::try_from(v).ok())
        }
        fn visit_f64<E>(self, _v: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_str<E>(self, _v: &str) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D2: serde::Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
            d.deserialize_any(self)
        }
    }
    deserializer.deserialize_option(LenientU64)
}

/// Lenient optional `f64` matching prior `Value::as_f64()`: yields `None` on non-numeric types.
fn de_opt_f64_lenient<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct LenientF64;
    impl<'de> serde::de::Visitor<'de> for LenientF64 {
        type Value = Option<f64>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("optional float")
        }
        fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
            Ok(Some(v as f64))
        }
        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v as f64))
        }
        fn visit_bool<E>(self, _v: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_str<E>(self, _v: &str) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D2: serde::Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
            d.deserialize_any(self)
        }
    }
    deserializer.deserialize_option(LenientF64)
}

#[derive(Deserialize)]
struct ChainBody {
    result: Option<Vec<ChainResult>>,
    error: Option<Value>,
}

#[derive(Deserialize)]
struct ChainResult {
    #[serde(rename = "underlyingSymbol")]
    underlying_symbol: Option<String>,
    #[serde(rename = "expirationDates", default, deserialize_with = "de_i64_vec_or_null")]
    expiration_dates: Vec<i64>,
    quote: Option<UnderlyingQuote>,
    #[serde(default, deserialize_with = "de_vec_or_null")]
    options: Vec<ExpiryBlock>,
}

#[derive(Deserialize)]
struct UnderlyingQuote {
    symbol: Option<String>,
    exchange: Option<String>,
    #[serde(rename = "quoteType")]
    quote_type: Option<String>,
    currency: Option<String>,
    #[serde(rename = "regularMarketPrice", default, deserialize_with = "de_opt_f64_lenient")]
    regular_market_price: Option<f64>,
    #[serde(
        rename = "regularMarketPreviousClose",
        default,
        deserialize_with = "de_opt_f64_lenient"
    )]
    regular_market_previous_close: Option<f64>,
}

#[derive(Deserialize)]
struct ExpiryBlock {
    #[serde(rename = "expirationDate")]
    expiration_date: Option<i64>,
    #[serde(default, deserialize_with = "de_vec_or_null")]
    calls: Vec<RawContract>,
    #[serde(default, deserialize_with = "de_vec_or_null")]
    puts: Vec<RawContract>,
}

#[derive(Deserialize)]
struct RawContract {
    #[serde(rename = "contractSymbol")]
    contract_symbol: Option<String>,
    #[serde(rename = "lastPrice", default, deserialize_with = "de_opt_f64_lenient")]
    last_price: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_f64_lenient")]
    bid: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_f64_lenient")]
    ask: Option<f64>,
    #[serde(default, deserialize_with = "de_opt_u64_lenient")]
    volume: Option<u64>,
    #[serde(rename = "openInterest", default, deserialize_with = "de_opt_u64_lenient")]
    open_interest: Option<u64>,
    #[serde(
        rename = "impliedVolatility",
        default,
        deserialize_with = "de_opt_f64_lenient"
    )]
    implied_volatility: Option<f64>,
    #[serde(rename = "inTheMoney")]
    in_the_money: Option<bool>,
}

#[inline]
fn positive(v: Option<f64>) -> Option<f64> {
    v.filter(|p| p.is_finite() && *p > 0.0)
}

fn parse(body: &str) -> Result<OptionChain, ProviderError> {
    let envelope: Envelope = serde_json::from_str(body)
        .map_err(|error| ProviderError::malformed(DataSource::Yahoo, error.to_string()))?;
    let chain_body = envelope
        .option_chain
        .ok_or_else(|| ProviderError::malformed(DataSource::Yahoo, "no option chain"))?;
    if let Some(error) = chain_body.error.filter(|e| !e.is_null()) {
        return Err(api_error(&error));
    }
    let results = chain_body
        .result
        .ok_or_else(|| ProviderError::malformed(DataSource::Yahoo, "no option chain"))?;
    let result = results.into_iter().next().ok_or_else(unknown)?;
    let quote = result.quote.as_ref();
    // Only the options on a US share or fund: what the chart of one is checked to be.
    if !is_us_stock(
        quote.and_then(|q| q.exchange.as_deref()),
        quote.and_then(|q| q.quote_type.as_deref()),
        quote.and_then(|q| q.currency.as_deref()),
    ) {
        return Err(unknown());
    }
    let underlying = result
        .underlying_symbol
        .as_deref()
        .or_else(|| quote.and_then(|q| q.symbol.as_deref()))
        .ok_or_else(|| ProviderError::malformed(DataSource::Yahoo, "no underlying"))?
        .to_uppercase();
    let mut expiries: Vec<i64> = result
        .expiration_dates
        .into_iter()
        .map(|seconds| seconds.div_euclid(DAY_S))
        .collect();
    expiries.sort_unstable();
    expiries.dedup();
    let listed = result.options.into_iter().next();
    let underlying_price = quote
        .and_then(|q| positive(q.regular_market_price).or_else(|| positive(q.regular_market_previous_close)));
    let (expiry, calls, puts) = match listed {
        Some(block) => {
            let mut calls: Vec<OptionQuote> = block.calls.into_iter().filter_map(contract).collect();
            calls.sort_unstable_by(|a, b| a.strike.total_cmp(&b.strike));
            let mut puts: Vec<OptionQuote> = block.puts.into_iter().filter_map(contract).collect();
            puts.sort_unstable_by(|a, b| a.strike.total_cmp(&b.strike));
            (
                block.expiration_date.map(|seconds| seconds.div_euclid(DAY_S)),
                calls,
                puts,
            )
        }
        None => (None, Vec::new(), Vec::new()),
    };
    Ok(OptionChain {
        underlying,
        underlying_price,
        expiry,
        calls,
        puts,
        expiries,
    })
}

/// One contract; `None` for an entry whose symbol is not one that can be charted.
fn contract(entry: RawContract) -> Option<OptionQuote> {
    let symbol = entry.contract_symbol?;
    let read = option::parse(&symbol)?;
    // Yahoo writes `0` for a side nobody is on.
    let bid = positive(entry.bid);
    let ask = positive(entry.ask);
    Some(OptionQuote {
        symbol: symbol.to_uppercase(),
        strike: read.strike(),
        last: positive(entry.last_price),
        close: None,
        bid,
        ask,
        volume: entry.volume,
        open_interest: entry.open_interest,
        // Yahoo works it out from the quote. With nobody on either side (before the open) what it
        // sends is a leftover of that sum, such as 3.1% for every strike.
        implied_volatility: positive(entry.implied_volatility).filter(|_| bid.or(ask).is_some()),
        in_the_money: entry.in_the_money == Some(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::fakes::Rig;
    use crate::yahoo::tests::venue;

    // 2026-12-18 and 2027-01-15 as Yahoo writes them: UTC midnight, in seconds.
    const CHAIN: &str = r#"{"optionChain":{"result":[{"underlyingSymbol":"AAPL",
        "expirationDates":[1797552000,1799971200],
        "quote":{"symbol":"AAPL","exchange":"NMS","quoteType":"EQUITY","currency":"USD",
            "regularMarketPrice":201.5},
        "options":[{"expirationDate":1797552000,"calls":[
            {"contractSymbol":"AAPL261218C00210000","strike":210.0,"lastPrice":1.2},
            {"contractSymbol":"AAPL261218C00200000","strike":200.0,"lastPrice":4.35,"bid":4.3,
             "ask":4.4,"volume":1200,"openInterest":5400,"impliedVolatility":0.25,
             "inTheMoney":true},
            {"strike":220.0}],
            "puts":[{"contractSymbol":"AAPL261218P00200000","strike":200.0,"lastPrice":2.1,
             "bid":0.0,"ask":0.0,"impliedVolatility":0.0312596875}]}]}],"error":null}}"#;

    #[test]
    fn a_chain_lists_its_dates_and_the_contracts_of_one_lowest_strike_first() {
        let chain = parse(CHAIN).expect("chain");
        assert_eq!(chain.underlying, "AAPL");
        assert_eq!(chain.underlying_price, Some(201.5));
        assert_eq!(chain.expiries.len(), 2);
        assert_eq!(chain.expiry, Some(chain.expiries[0]));
        let strikes: Vec<f64> = chain.calls.iter().map(|call| call.strike).collect();
        assert_eq!(
            strikes,
            [200.0, 210.0],
            "an entry with no symbol is left out"
        );
        let at = &chain.calls[0];
        assert_eq!(
            (at.last, at.bid, at.ask),
            (Some(4.35), Some(4.3), Some(4.4))
        );
        assert_eq!((at.volume, at.open_interest), (Some(1200), Some(5400)));
        assert_eq!(at.implied_volatility, Some(0.25));
        assert!(at.in_the_money);
        // What Yahoo leaves out or writes as zero is unknown, not zero.
        assert_eq!((chain.puts[0].bid, chain.puts[0].ask), (None, None));
        assert_eq!(chain.puts[0].implied_volatility, None, "nobody quotes it");
        assert_eq!(chain.calls[1].volume, None);
    }

    #[test]
    fn a_chain_is_asked_for_with_the_cookie_and_crumb_and_the_expirys_utc_midnight() {
        let rig = Rig::new();
        rig.http
            .on_raw("fc.yahoo.com", 404, "", &["A3=cookie; Path=/"]);
        rig.http.on("getcrumb", "crumb1");
        rig.http.on("/v7/finance/options/", CHAIN);
        rig.http.on("/v7/finance/options/", CHAIN);
        let day = parse(CHAIN).expect("chain").expiries[0];
        let yahoo = venue(&rig);
        for _ in 0..2 {
            yahoo.fetch_option_chain("aapl", Some(day)).expect("chain");
        }
        let chains: Vec<_> = rig
            .http
            .sent()
            .into_iter()
            .filter(|sent| sent.url.contains("/v7/finance/options/"))
            .collect();
        // None goes bare, and the session of the first is reused by the second.
        assert_eq!(chains.len(), 2);
        for sent in chains {
            assert_eq!(
                sent.url,
                "https://query1.finance.yahoo.com/v7/finance/options/AAPL?date=1797552000&crumb=crumb1"
            );
            assert!(
                sent.headers
                    .contains(&("Cookie".to_owned(), "A3=cookie".to_owned())),
                "{:?}",
                sent.headers
            );
        }
    }

    #[test]
    fn a_market_with_no_options_has_no_dates_and_one_unknown_is_an_error() {
        let none = r#"{"optionChain":{"result":[{"underlyingSymbol":"XYZ","expirationDates":[],
            "quote":{"exchange":"NYQ","quoteType":"EQUITY","currency":"USD"},"options":[]}]}}"#;
        let chain = parse(none).expect("an answer");
        assert!(chain.expiries.is_empty() && chain.expiry.is_none() && chain.calls.is_empty());
        let unlisted = r#"{"optionChain":{"result":[],"error":null}}"#;
        assert_eq!(parse(unlisted), Err(unknown()));
        // A London share is not one whose options are charted here.
        let abroad = r#"{"optionChain":{"result":[{"underlyingSymbol":"VOD.L",
            "quote":{"exchange":"LSE","quoteType":"EQUITY","currency":"GBp"}}]}}"#;
        assert_eq!(parse(abroad), Err(unknown()));
    }

    #[test]
    fn parser_handles_null_arrays_null_dates_bad_counts_and_previous_close_fallback() {
        let null_arrays = r#"{"optionChain":{"result":[{"underlyingSymbol":"AAPL",
            "expirationDates":[1797552000, null, "bad"],
            "quote":{"symbol":"AAPL","exchange":"NMS","quoteType":"EQUITY","currency":"USD",
                "regularMarketPrice":0.0,"regularMarketPreviousClose":198.4},
            "options":[{"expirationDate":1797552000,"calls":null,"puts":[
                {"contractSymbol":"AAPL261218P00200000","strike":200.0,"lastPrice":3.25,
                 "bid":0.0,"ask":0.0,"volume":-1,"openInterest":100.0}]}]}],"error":null}}"#;
        let chain = parse(null_arrays).expect("lenient chain");
        assert_eq!(chain.underlying_price, Some(198.4));
        assert_eq!(chain.expiries.len(), 1);
        assert!(chain.calls.is_empty());
        assert_eq!(chain.puts.len(), 1);
        assert_eq!(chain.puts[0].last, Some(3.25));
        assert_eq!((chain.puts[0].volume, chain.puts[0].open_interest), (None, None));

        let all_nulls = r#"{"optionChain":{"result":[{"underlyingSymbol":"AAPL",
            "expirationDates":null,"options":null,
            "quote":{"symbol":"AAPL","exchange":"NMS","quoteType":"EQUITY","currency":"USD",
                "regularMarketPreviousClose":199.0}}],"error":null}}"#;
        let empty = parse(all_nulls).expect("null expirationDates & options");
        assert!(empty.expiries.is_empty() && empty.calls.is_empty() && empty.puts.is_empty());
        assert_eq!(empty.underlying_price, Some(199.0));
    }
}
