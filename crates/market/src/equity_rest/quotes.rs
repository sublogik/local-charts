//! Stock snapshots for watchlists. Batching keeps a whole short list at one request.
use super::{Equities, valid_ticker};
use crate::error::{ErrorKind, ProviderError};
use crate::venue::quotes::{Fetched, QuoteRequest, QuoteSource};
use degenview_market_core::exchange::Market;
use degenview_market_core::market::quote::{SourceQuote, VolumeKind};
use degenview_market_core::market::session;
use serde_json::Value;
use std::collections::HashMap;

fn positive(row: &Value, field: &str) -> Option<f64> {
    row.pointer(field)?
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.0)
}

fn snapshot(row: &Value, massive: bool, now: i64) -> Option<SourceQuote> {
    let (price, previous, at, volume) = if massive {
        (
            positive(row, "/lastTrade/p").or_else(|| positive(row, "/day/c"))?,
            positive(row, "/prevDay/c"),
            row.pointer("/lastTrade/t")
                .and_then(Value::as_i64)
                .map(|t| t / 1_000_000),
            positive(row, "/day/v"),
        )
    } else {
        (
            positive(row, "/quote/lastPrice")
                .or_else(|| positive(row, "/regular/regularMarketLastPrice"))?,
            positive(row, "/quote/closePrice"),
            row.pointer("/quote/tradeTime").and_then(Value::as_i64),
            positive(row, "/quote/totalVolume"),
        )
    };
    let timestamp_ms = at.filter(|t| *t > 0);
    Some(SourceQuote {
        price,
        previous_day_price: previous,
        timestamp_ms,
        trade_time_unknown: timestamp_ms.is_none(),
        volume_24h: volume,
        volume_kind: volume.map(|_| VolumeKind::Shares),
        market_closed: !session::is_open(now),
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
        let mut symbols = Vec::new();
        for req in requests {
            let name = req.symbol.as_str();
            if !valid_ticker(name) {
                return Err(Self::error(ErrorKind::UnknownSymbol));
            }
            symbols.push(name);
        }
        if symbols.is_empty() {
            return Ok(Fetched::from_quotes(HashMap::new()));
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
        let mut quotes = HashMap::new();
        let mut push = |name: &str, row: &Value| {
            let symbol = name.replace('/', ".");
            if symbols.contains(&symbol.as_str())
                && let Some(value) = snapshot(row, MASSIVE, self.clock.now_ms())
            {
                quotes.insert(symbol, value);
            }
        };
        if MASSIVE {
            if body["status"] == "NOT_AUTHORIZED" {
                return Err(Self::error(ErrorKind::NotInPlan));
            }
            for row in body["tickers"]
                .as_array()
                .ok_or_else(|| ProviderError::malformed(Self::ID, "tickers"))?
            {
                if let Some(ticker) = row["ticker"].as_str() {
                    push(ticker, row);
                }
            }
        } else {
            for (key, row) in body
                .as_object()
                .ok_or_else(|| ProviderError::malformed(Self::ID, "quotes"))?
            {
                push(key, row);
            }
        }
        Ok(Fetched::from_quotes(quotes))
    }
}
