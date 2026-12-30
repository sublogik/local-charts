//! Watchlist prices: the program's latest trade of each share and the close before it, one call
//! for a round. A share it has no price for (not listed, or no subscription) is left out of the
//! answer, so it is shown as having none; one that found every market data line in use is said to
//! be waiting (`Outcome::waiting`).

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::error::ProviderError;
use crate::ports::gateway::{MarketDataKind, PriceBasis};
use crate::venue::quotes::{Fetched, Outcome, QuoteRequest, QuoteSource};
use local_charts_market_core::DataSource;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::market::quote::{
    BrokerLevels, ExtendedQuote, QuoteDelivery, SourceQuote,
};
use std::collections::HashMap;
use std::sync::Arc;

/// The most shares priced in one round: the program lets a connection hold some 100 prices.
const BATCH: usize = 50;

impl QuoteSource for Ibkr {
    fn batch_size(&self, _market: Market) -> usize {
        BATCH
    }

    fn fetch_quotes(
        &self,
        _market: Market,
        requests: &[QuoteRequest],
    ) -> Result<Fetched, ProviderError> {
        let tickers: Vec<String> = requests
            .iter()
            .map(|request| wire::ticker(request.symbol.as_str()))
            .collect();
        let asked: Vec<&str> = tickers
            .iter()
            .map(String::as_str)
            .filter(|id| !DataSource::Ibkr.is_continuous_future(id))
            .collect();
        if asked.is_empty() {
            return Ok(Fetched::from_quotes(HashMap::new()));
        }
        let priced = self.gateway.priced(&asked).map_err(provider_error)?;
        let waiting = requests
            .iter()
            .zip(&tickers)
            .filter(|(_, ticker)| priced.waiting.contains(ticker))
            .map(|(request, _)| request.symbol.as_str().to_owned())
            .collect();
        let by_ticker: HashMap<String, _> = priced
            .prices
            .into_iter()
            .map(|price| (price.ticker.clone(), price))
            .collect();
        let quotes = requests
            .iter()
            .zip(&tickers)
            .filter_map(|(request, ticker)| {
                let price = by_ticker.get(ticker)?;
                let previous_close_only = price.basis == PriceBasis::PreviousClose;
                let trade_at_ms = (price.basis == PriceBasis::Trade)
                    .then_some(price.trade_at_ms)
                    .flatten();
                // A midpoint has no trade time. Only the receipt of live sides during
                // the session can date it. An untimed trade stays untimed.
                let timestamp_ms = match price.basis {
                    PriceBasis::Midpoint => (!price.closed
                        && price.data_kind == MarketDataKind::Realtime
                        && price.received_at_ms > 0)
                        .then_some(price.received_at_ms),
                    _ => trade_at_ms,
                };
                let delivery = QuoteDelivery {
                    kind: price.data_kind,
                    received_at_ms: price.received_at_ms,
                };
                let symbol = request.symbol.as_str();
                let us_stock = DataSource::Ibkr.has_extended_hours(symbol);
                let close = if previous_close_only {
                    Some(price.last)
                } else {
                    price.previous_close
                };
                let broker_levels = if us_stock {
                    BrokerLevels::new(price.bid, price.ask, close, delivery).map(Arc::new)
                } else {
                    None
                };
                let extended = trade_at_ms.filter(|_| us_stock).and_then(|at| {
                    ExtendedQuote::ibkr_trade(
                        price.last,
                        at,
                        delivery,
                        close,
                        None,
                        price.received_at_ms,
                    )
                });
                Some((
                    symbol.to_owned(),
                    SourceQuote {
                        price: price.last,
                        previous_day_price: if previous_close_only {
                            None
                        } else {
                            price.previous_close
                        },
                        timestamp_ms,
                        delivery: Some(delivery),
                        broker_levels,
                        extended,
                        trade_time_unknown: timestamp_ms.is_none(),
                        market_closed: price.closed,
                        delayed: price.data_kind.is_delayed(),
                        previous_close_only,
                        ..SourceQuote::default()
                    },
                ))
            })
            .collect();
        Ok(Outcome {
            quotes,
            waiting,
            ..Outcome::default()
        }
        .into())
    }
}
