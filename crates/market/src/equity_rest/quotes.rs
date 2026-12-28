//! Multi-asset snapshots for watchlists (stocks, futures, indices, forex, crypto).
//! Batching keeps a whole short list at one request per market endpoint.
use super::{Equities, encode_schwab_symbol, valid_ticker_for};
use crate::error::{ErrorKind, ProviderError};
use crate::venue::quotes::{Fetched, Outcome, QuoteRequest, QuoteSource};
use local_charts_market_core::DataSource;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::market::broker_asset::{BrokerAsset, massive_asset, schwab_asset};
use local_charts_market_core::market::quote::{SourceQuote, VolumeKind};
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

#[cfg(test)]
pub(super) fn snapshot(row: &Value, massive: bool, now: i64) -> Option<SourceQuote> {
    snapshot_for("SPY", row, massive, now)
}

fn snapshot_for(symbol: &str, row: &Value, massive: bool, now: i64) -> Option<SourceQuote> {
    let source = if massive {
        DataSource::Massive
    } else {
        DataSource::Schwab
    };
    let closed = !source.market_grid(symbol).is_market_open(now);
    let (price, previous, timestamp_ms, volume) = if massive {
        (
            positive(row, "/lastTrade/p")
                .or_else(|| positive(row, "/day/c"))
                .or_else(|| {
                    match (positive(row, "/lastQuote/b"), positive(row, "/lastQuote/a")) {
                        (Some(b), Some(a)) => Some((b + a) * 0.5),
                        _ => None,
                    }
                })?,
            positive(row, "/prevDay/c"),
            row.pointer("/lastTrade/t")
                .or_else(|| row.pointer("/lastQuote/t"))
                .and_then(Value::as_i64)
                .map(|t| t / 1_000_000)
                .filter(|t| *t > 0),
            positive(row, "/day/v"),
        )
    } else {
        let (price, at) = if let Some(last) = positive(row, "/quote/lastPrice") {
            (last, trade_time(row, "/quote/tradeTime"))
        } else if let Some(regular) = positive(row, "/regular/regularMarketLastPrice") {
            (
                regular,
                trade_time(row, "/regular/regularMarketTradeTime")
                    .or_else(|| trade_time(row, "/quote/tradeTime")),
            )
        } else if let Some(mark) = positive(row, "/quote/mark") {
            (mark, trade_time(row, "/quote/quoteTime"))
        } else {
            let (Some(bid), Some(ask)) = (
                positive(row, "/quote/bidPrice"),
                positive(row, "/quote/askPrice"),
            ) else {
                return None;
            };
            ((bid + ask) * 0.5, trade_time(row, "/quote/quoteTime"))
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
        market_closed: closed,
        ..SourceQuote::default()
    })
}

fn index_snapshot(symbol: &str, row: &Value, now: i64) -> Option<SourceQuote> {
    let price = positive(row, "/value").or_else(|| positive(row, "/session/close"))?;
    let previous = positive(row, "/session/previous_close");
    let timestamp_ms = row
        .pointer("/last_updated")
        .and_then(Value::as_i64)
        .map(|t| {
            if t > 10_000_000_000_000 {
                t / 1_000_000
            } else {
                t
            }
        })
        .filter(|t| *t > 0);
    Some(SourceQuote {
        price,
        previous_day_price: previous,
        timestamp_ms,
        trade_time_unknown: timestamp_ms.is_none(),
        market_closed: !DataSource::Massive.market_grid(symbol).is_market_open(now),
        ..SourceQuote::default()
    })
}

fn normalize_schwab(raw: &str) -> Cow<'_, str> {
    if raw.starts_with('/') || schwab_asset(raw) == BrokerAsset::Forex {
        Cow::Borrowed(raw)
    } else if raw.contains('/') {
        Cow::Owned(raw.replace('/', "."))
    } else {
        Cow::Borrowed(raw)
    }
}

impl<const MASSIVE: bool> Equities<MASSIVE> {
    fn fetch_massive_group(
        &self,
        url: &str,
        allowed: &HashSet<&str>,
        indices: bool,
        now: i64,
        outcome: &mut Outcome,
    ) -> Result<(), ProviderError> {
        let response = self.get(url)?;
        let body: Value = serde_json::from_str(&response)
            .map_err(|_| ProviderError::malformed(Self::ID, "quotes"))?;
        if let Some(status) = body["status"].as_str() {
            super::wire::check_status(Self::ID, status)?;
        }
        let field = if indices { "results" } else { "tickers" };
        for row in body[field]
            .as_array()
            .ok_or_else(|| ProviderError::malformed(Self::ID, field))?
        {
            if let Some(ticker) = row["ticker"].as_str()
                && allowed.contains(ticker)
            {
                let parsed = if indices {
                    index_snapshot(ticker, row, now)
                } else {
                    snapshot_for(ticker, row, true, now)
                };
                if let Some(value) = parsed {
                    outcome.quotes.insert(ticker.to_owned(), value);
                }
            }
        }
        Ok(())
    }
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
            if valid_ticker_for(MASSIVE, name) {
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
        let now = self.clock.now_ms();
        if MASSIVE {
            let (mut stocks, mut forex, mut crypto, mut indices) =
                (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for sym in symbols {
                match massive_asset(sym) {
                    BrokerAsset::Index => indices.push(sym),
                    BrokerAsset::Forex => forex.push(sym),
                    BrokerAsset::Crypto => crypto.push(sym),
                    BrokerAsset::Stock | BrokerAsset::Future => stocks.push(sym),
                }
            }
            if !stocks.is_empty() {
                let list = stocks.join(",");
                let url = format!(
                    "https://api.massive.com/v2/snapshot/locale/us/markets/stocks/tickers?tickers={list}"
                );
                self.fetch_massive_group(&url, &allowed, false, now, &mut outcome)?;
            }
            if !forex.is_empty() {
                let list = forex.join(",");
                let url = format!(
                    "https://api.massive.com/v2/snapshot/locale/global/markets/forex/tickers?tickers={list}"
                );
                self.fetch_massive_group(&url, &allowed, false, now, &mut outcome)?;
            }
            if !crypto.is_empty() {
                let list = crypto.join(",");
                let url = format!(
                    "https://api.massive.com/v2/snapshot/locale/global/markets/crypto/tickers?tickers={list}"
                );
                self.fetch_massive_group(&url, &allowed, false, now, &mut outcome)?;
            }
            if !indices.is_empty() {
                let list = indices.join(",");
                let url =
                    format!("https://api.massive.com/v3/snapshot/indices?ticker.any_of={list}");
                self.fetch_massive_group(&url, &allowed, true, now, &mut outcome)?;
            }
        } else {
            let names = symbols
                .iter()
                .map(|s| encode_schwab_symbol(s))
                .collect::<Vec<_>>()
                .join(",");
            let url = format!(
                "https://api.schwabapi.com/marketdata/v1/quotes?symbols={names}&fields=quote,regular"
            );
            let response = self.get(&url)?;
            let body: Value = serde_json::from_str(&response)
                .map_err(|_| ProviderError::malformed(Self::ID, "quotes"))?;
            let map = body
                .as_object()
                .ok_or_else(|| ProviderError::malformed(Self::ID, "quotes"))?;
            if let Some(invalid) = map
                .get("errors")
                .and_then(|e| e.get("invalidSymbols"))
                .and_then(Value::as_array)
            {
                for item in invalid.iter().filter_map(Value::as_str) {
                    let symbol = normalize_schwab(item);
                    if allowed.contains(symbol.as_ref()) {
                        outcome.rejected.insert(symbol.into_owned());
                    }
                }
            }
            for (key, row) in map {
                let symbol = normalize_schwab(key);
                if allowed.contains(symbol.as_ref())
                    && let Some(value) = snapshot_for(symbol.as_ref(), row, false, now)
                {
                    outcome.quotes.insert(symbol.into_owned(), value);
                }
            }
        }
        Ok(outcome.into())
    }
}
