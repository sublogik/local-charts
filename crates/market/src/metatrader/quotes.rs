//! Watchlist prices: the last tick, and the close of the day before.

use super::{MetaTrader, failed};
use crate::error::ProviderError;
use crate::venue::quotes::{Fetched, Outcome, QuoteRequest, QuoteSource};
use local_charts_market_core::Timeframe;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::market::quote::SourceQuote;

/// How long after its last tick a market still counts as trading: a quiet symbol ticks every few
/// minutes.
const OPEN_FOR_MS: i64 = 10 * 60_000;

impl QuoteSource for MetaTrader {
    fn batch_size(&self, _market: Market) -> usize {
        50
    }

    fn glances(&self, symbol: &str) -> bool {
        self.terminal.watches(symbol)
    }

    fn fetch_quotes(
        &self,
        _market: Market,
        requests: &[QuoteRequest],
    ) -> Result<Fetched, ProviderError> {
        let mut outcome = Outcome {
            complete: true,
            ..Outcome::default()
        };
        for request in requests {
            let symbol = request.symbol.as_str();
            match self.quote(symbol) {
                Ok(Some(quote)) => {
                    outcome.quotes.insert(symbol.to_owned(), quote);
                }
                // Listed, and not traded yet.
                Ok(None) => {}
                Err(error) if error.kind == crate::error::ErrorKind::UnknownSymbol => {
                    outcome.rejected.insert(symbol.to_owned());
                }
                Err(error) => outcome.failed.push((vec![symbol.to_owned()], error)),
            }
        }
        Ok(outcome.into())
    }
}

/// How far ahead of this computer's clock a tick may be stamped and still be taken at its word:
/// two clocks seldom agree to the second.
const CLOCKS_DIFFER_MS: i64 = 5 * 60_000;

impl MetaTrader {
    fn quote(&self, symbol: &str) -> Result<Option<SourceQuote>, ProviderError> {
        let Some(tick) = self.terminal.tick(symbol).map_err(failed)? else {
            return Ok(None);
        };
        let Some(age) = self.clock.now_ms().checked_sub(tick.time_ms) else {
            return Ok(None);
        };
        // A wrong broker clock can put the tick far ahead of us. The price is still the last one,
        // but its time cannot tell when it traded or which previous close to use.
        if age < -CLOCKS_DIFFER_MS {
            return Ok(Some(SourceQuote {
                price: tick.price,
                trade_time_unknown: true,
                ..SourceQuote::default()
            }));
        }
        // The tick and the daily history may advance on different reads. Look back
        // from the tick, skipping its own day if the terminal has opened that bar.
        let days = self
            .terminal
            .before(symbol, Timeframe::DAY_1, tick.time_ms, 2)
            .map_err(failed)?;
        let previous = days
            .iter()
            .rfind(|day| day.close_time < tick.time_ms)
            .map(|day| day.close);
        Ok(Some(SourceQuote {
            price: tick.price,
            previous_day_price: previous,
            volume_24h: None,
            volume_kind: None,
            timestamp_ms: Some(tick.time_ms),
            trade_time_unknown: false,
            extended: None,
            market_closed: age > OPEN_FOR_MS,
            ..SourceQuote::default()
        }))
    }
}
