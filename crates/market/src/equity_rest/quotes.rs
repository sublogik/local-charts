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

/// Only a trade's own clock may qualify it for a price alert. Quotes and marks
/// can still price a row without pretending their update was a transaction.
fn midpoint(row: &Value, bid: &str, ask: &str) -> Option<f64> {
    let (bid, ask) = (positive(row, bid)?, positive(row, ask)?);
    (bid <= ask).then_some(bid * 0.5 + ask * 0.5)
}

fn massive_price(row: &Value, asset: BrokerAsset) -> Option<(f64, Option<i64>)> {
    if let Some(last) = positive(row, "/lastTrade/p") {
        let at = trade_time(row, "/lastTrade/t")
            .map(|t| t / 1_000_000)
            .filter(|t| *t > 0);
        return Some((last, at));
    }
    let mid = || midpoint(row, "/lastQuote/b", "/lastQuote/a");
    let close = || positive(row, "/day/c");
    // Spot FX is quoted on the bid and ask. Prefer those to a daily aggregate.
    let price = if asset == BrokerAsset::Forex {
        mid().or_else(close)
    } else {
        close().or_else(mid)
    }?;
    Some((price, None))
}

fn schwab_price(row: &Value) -> Option<(f64, Option<i64>)> {
    if let Some(last) = positive(row, "/quote/lastPrice") {
        return Some((last, trade_time(row, "/quote/tradeTime")));
    }
    if let Some(regular) = positive(row, "/regular/regularMarketLastPrice") {
        return Some((regular, trade_time(row, "/regular/regularMarketTradeTime")));
    }
    let price = positive(row, "/quote/mark")
        .or_else(|| midpoint(row, "/quote/bidPrice", "/quote/askPrice"))?;
    Some((price, None))
}

fn volume(row: &Value, field: &str, asset: BrokerAsset) -> Option<(f64, VolumeKind)> {
    let kind = match asset {
        BrokerAsset::Stock => VolumeKind::Shares,
        BrokerAsset::Future => VolumeKind::Contracts,
        BrokerAsset::Crypto => VolumeKind::Base,
        BrokerAsset::Index | BrokerAsset::Forex => return None,
    };
    let volume = row.pointer(field)?.as_f64()?;
    (volume.is_finite() && volume >= 0.0).then_some((volume, kind))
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
    let ((price, timestamp_ms), previous, quantity) = if massive {
        let asset = massive_asset(symbol);
        (
            massive_price(row, asset)?,
            positive(row, "/prevDay/c"),
            volume(row, "/day/v", asset),
        )
    } else {
        (
            schwab_price(row)?,
            positive(row, "/quote/closePrice"),
            volume(row, "/quote/totalVolume", schwab_asset(symbol)),
        )
    };
    let (volume_24h, volume_kind) = quantity.unzip();
    Some(SourceQuote {
        price,
        previous_day_price: previous,
        timestamp_ms,
        trade_time_unknown: timestamp_ms.is_none(),
        volume_24h,
        volume_kind,
        delayed: !massive && row["realtime"].as_bool() == Some(false),
        market_closed: closed,
        ..SourceQuote::default()
    })
}

fn index_snapshot(symbol: &str, row: &Value, now: i64) -> Option<SourceQuote> {
    let latest = positive(row, "/value");
    let price = latest.or_else(|| positive(row, "/session/close"))?;
    let previous = positive(row, "/session/previous_close");
    let timestamp_ms = latest
        .and_then(|_| trade_time(row, "/last_updated"))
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
        requested: &[&str],
        indices: bool,
        now: i64,
        outcome: &mut Outcome,
    ) -> Result<(), ProviderError> {
        let response = self.get(url)?;
        let body: Value = serde_json::from_str(&response)
            .map_err(|_| ProviderError::malformed(Self::ID, "quotes"))?;
        let status = body["status"].as_str();
        if let Some(status) = status {
            super::wire::check_status(Self::ID, status)?;
        }
        let field = if indices { "results" } else { "tickers" };
        for row in body[field]
            .as_array()
            .ok_or_else(|| ProviderError::malformed(Self::ID, field))?
        {
            if let Some(ticker) = row["ticker"].as_str()
                && requested.contains(&ticker)
            {
                let parsed = if indices {
                    index_snapshot(ticker, row, now)
                } else {
                    snapshot_for(ticker, row, true, now)
                };
                if let Some(mut value) = parsed {
                    value.delayed = status == Some("DELAYED")
                        || row["timeframe"]
                            .as_str()
                            .is_some_and(|s| s.eq_ignore_ascii_case("delayed"));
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
            let groups = [
                (
                    stocks,
                    "v2/snapshot/locale/us/markets/stocks/tickers?tickers",
                    false,
                ),
                (
                    forex,
                    "v2/snapshot/locale/global/markets/forex/tickers?tickers",
                    false,
                ),
                (
                    crypto,
                    "v2/snapshot/locale/global/markets/crypto/tickers?tickers",
                    false,
                ),
                (indices, "v3/snapshot/indices?ticker.any_of", true),
            ];
            let mut groups = groups.into_iter().filter(|(group, _, _)| !group.is_empty());
            while let Some((mut group, endpoint, indices)) = groups.next() {
                let url = format!("https://api.massive.com/{endpoint}={}", group.join(","));
                if let Err(error) =
                    self.fetch_massive_group(&url, &group, indices, now, &mut outcome)
                {
                    // A single failed request still reaches the engine's symbol isolation.
                    if group.len() == allowed.len() && outcome.rejected.is_empty() {
                        return Err(error);
                    }
                    // A product may be outside the plan while others still work. A
                    // throttled or invalid account cannot serve the remaining products.
                    let stop = matches!(
                        error.kind,
                        ErrorKind::RateLimited
                            | ErrorKind::Unauthorized
                            | ErrorKind::MissingKey
                            | ErrorKind::Blocked
                    );
                    if stop {
                        group.extend(groups.by_ref().flat_map(|(rest, _, _)| rest));
                    }
                    outcome
                        .failed
                        .push((group.into_iter().map(str::to_owned).collect(), error));
                }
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
