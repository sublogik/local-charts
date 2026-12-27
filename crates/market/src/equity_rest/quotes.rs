//! Stock snapshots for watchlists. Batching keeps a whole short list at one request.
use super::{Equities, valid_ticker};
use crate::error::{ErrorKind, ProviderError};
use crate::venue::quotes::{Fetched, Outcome, QuoteRequest, QuoteSource};
use local_charts_market_core::exchange::Market;
use local_charts_market_core::market::quote::{SourceQuote, VolumeKind};
use local_charts_market_core::market::session;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

fn positive(row: &Value, field: &str) -> Option<f64> {
    row.pointer(field)?
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.0)
}

fn trade_time(row: &Value, field: &str) -> Option<i64> {
    row.pointer(field)
        .and_then(Value::as_i64)
        .filter(|t| *t > 0)
}

pub(super) fn snapshot(row: &Value, massive: bool, now: i64) -> Option<SourceQuote> {
    let (price, previous, timestamp_ms, volume) = if massive {
        (
            positive(row, "/lastTrade/p").or_else(|| positive(row, "/day/c"))?,
            positive(row, "/prevDay/c"),
            row.pointer("/lastTrade/t")
                .and_then(Value::as_i64)
                .map(|t| t / 1_000_000)
                .filter(|t| *t > 0),
            positive(row, "/day/v"),
        )
    } else {
        let (price, at) = if let Some(last) = positive(row, "/quote/lastPrice") {
            (last, trade_time(row, "/quote/tradeTime"))
        } else {
            (
                positive(row, "/regular/regularMarketLastPrice")?,
                trade_time(row, "/regular/regularMarketTradeTime")
                    .or_else(|| trade_time(row, "/quote/tradeTime")),
            )
        };
        (
            price,
            positive(row, "/quote/closePrice"),
            at,
            positive(row, "/quote/totalVolume"),
        )
    };
    Some(SourceQuote {
        price,
        previous_day_price: previous,
        timestamp_ms,
        trade_time_unknown: timestamp_ms.is_none(),
        volume_24h: volume,
        volume_kind: volume.map(|_| VolumeKind::Shares),
        market_closed: !session::is_trading(now),
        ..SourceQuote::default()
    })
}

impl<const MASSIVE: bool> QuoteSource for Equities<MASSIVE> {
    fn batch_size(&self, _market: Market) -> usize {
        50
    }

    fn fetch_quotes(
        &self,
        _market: Market,
        requests: &[QuoteRequest],
    ) -> Result<Fetched, ProviderError> {
        let mut symbols = Vec::with_capacity(requests.len());
        let mut allowed = HashSet::with_capacity(requests.len());
        let mut outcome = Outcome::default();
        for req in requests {
            let name = req.symbol.as_str();
            if valid_ticker(name) {
                if allowed.insert(name) {
                    symbols.push(name);
                }
            } else {
                outcome.rejected.insert(name.to_owned());
            }
        }
        if symbols.is_empty() {
            return if outcome.rejected.is_empty() {
                Ok(Fetched::from_quotes(HashMap::new()))
            } else {
                Err(Self::error(ErrorKind::UnknownSymbol))
            };
        }
        let list = symbols.join(",");
        let url = if MASSIVE {
            format!(
                "https://api.massive.com/v2/snapshot/locale/us/markets/stocks/tickers?tickers={list}"
            )
        } else {
            let names = list.replace('.', "%2F");
            format!(
                "https://api.schwabapi.com/marketdata/v1/quotes?symbols={names}&fields=quote,regular"
            )
        };
        let response = self.get(&url)?;
        let body: Value = serde_json::from_str(&response)
            .map_err(|_| ProviderError::malformed(Self::ID, "quotes"))?;
        let now = self.clock.now_ms();
        fn normalize(raw: &str) -> Cow<'_, str> {
            if raw.contains('/') {
                Cow::Owned(raw.replace('/', "."))
            } else {
                Cow::Borrowed(raw)
            }
        }
        if MASSIVE {
            if let Some(status) = body["status"].as_str() {
                super::wire::check_status(Self::ID, status)?;
            }
            for row in body["tickers"]
                .as_array()
                .ok_or_else(|| ProviderError::malformed(Self::ID, "tickers"))?
            {
                if let Some(ticker) = row["ticker"].as_str() {
                    let symbol = normalize(ticker);
                    if allowed.contains(symbol.as_ref())
                        && let Some(value) = snapshot(row, MASSIVE, now)
                    {
                        outcome.quotes.insert(symbol.into_owned(), value);
                    }
                }
            }
        } else {
            let map = body
                .as_object()
                .ok_or_else(|| ProviderError::malformed(Self::ID, "quotes"))?;
            if let Some(invalid) = map
                .get("errors")
                .and_then(|e| e.get("invalidSymbols"))
                .and_then(Value::as_array)
            {
                for item in invalid.iter().filter_map(Value::as_str) {
                    let symbol = normalize(item);
                    if allowed.contains(symbol.as_ref()) {
                        outcome.rejected.insert(symbol.into_owned());
                    }
                }
            }
            for (key, row) in map {
                let symbol = normalize(key);
                if allowed.contains(symbol.as_ref())
                    && let Some(value) = snapshot(row, MASSIVE, now)
                {
                    outcome.quotes.insert(symbol.into_owned(), value);
                }
            }
        }
        Ok(outcome.into())
    }
}
