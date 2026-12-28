//! Watchlist prices: the program's latest trade of each share and the close before it, one call
//! for a round. A share it has no price for (not listed, or no subscription) is left out of the
//! answer, so it is shown as having none.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::error::ProviderError;
use crate::ports::gateway::PriceBasis;
use crate::venue::quotes::{Fetched, QuoteRequest, QuoteSource};
use local_charts_market_core::exchange::Market;
use local_charts_market_core::market::quote::{QuoteDelivery, SourceQuote};
use std::collections::HashMap;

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
            .filter(|id| !local_charts_market_core::DataSource::Ibkr.is_continuous_future(id))
            .collect();
        if asked.is_empty() {
            return Ok(Fetched::from_quotes(HashMap::new()));
        }
        let prices = self.gateway.prices(&asked).map_err(provider_error)?;
        let by_ticker: HashMap<String, _> = prices
            .into_iter()
            .map(|price| (price.ticker.clone(), price))
            .collect();
        let quotes = requests
            .iter()
            .zip(&tickers)
            .filter_map(|(request, ticker)| {
                let price = by_ticker.get(ticker)?;
                let previous_close_only = price.basis == PriceBasis::PreviousClose;
                let trade_at_ms = (!previous_close_only)
                    .then_some(price.trade_at_ms)
                    .flatten();
                Some((
                    request.symbol.as_str().to_owned(),
                    SourceQuote {
                        price: price.last,
                        previous_day_price: if previous_close_only {
                            None
                        } else {
                            price.previous_close
                        },
                        timestamp_ms: trade_at_ms,
                        delivery: Some(QuoteDelivery {
                            kind: price.data_kind,
                            received_at_ms: price.received_at_ms,
                        }),
                        trade_time_unknown: previous_close_only || trade_at_ms.is_none(),
                        market_closed: price.closed,
                        delayed: price.data_kind.is_delayed(),
                        previous_close_only,
                        ..SourceQuote::default()
                    },
                ))
            })
            .collect();
        Ok(Fetched::from_quotes(quotes))
    }
}
