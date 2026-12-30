//! Route reported trades from the ordinary shared market-data lines. Tick
//! 375 contains the trade price and its own timestamp in the same message.
//! A Last price beside an independently timed tick is not such evidence.

use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use local_charts_market::ports::gateway::ticker;
use local_charts_market_core::lock::{read, write};
use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;
use std::sync::RwLock;

#[derive(Default)]
pub(crate) struct Routes(RwLock<HashMap<String, (String, WatchlistQuoteBook)>>);

impl Routes {
    pub(crate) fn replace(&self, book: &WatchlistQuoteBook, instruments: &[InstrumentId]) {
        *write(&self.0) = instruments
            .iter()
            .filter(|i| i.source == DataSource::Ibkr)
            .map(|i| (ticker(&i.symbol), (i.key(), book.clone())))
            .collect();
    }

    pub(crate) fn trade(&self, ticker: &str, wire: &str, received_at_ms: i64) {
        let routes = read(&self.0);
        let Some((key, book)) = routes.get(ticker) else {
            return;
        };
        let mut parts = wire.split(';');
        let Some(last) = parts
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|p| p.is_finite() && *p > 0.)
        else {
            return;
        };
        // A reported odd lot can have size zero. A missing or negative size
        // is not a usable trade.
        if !parts
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|s| s.is_finite() && s >= 0.)
        {
            return;
        }
        let Some(at) = parts.next().and_then(|s| s.parse::<i64>().ok()) else {
            return;
        };
        let quote = WatchlistQuote {
            last: Some(last),
            timestamp_ms: Some(at),
            freshness: Freshness::Live,
            delivery: Some(QuoteDelivery {
                kind: MarketDataKind::Realtime,
                received_at_ms,
            }),
            ..Default::default()
        };
        if quote.verified_live(DataSource::Ibkr, received_at_ms) {
            book.alerts().send(key, &quote);
        }
    }
}

/// The shared gateway decides which lines fit. Keep asking for existing
/// lines first. Finite candle requests run for every market independently.
#[derive(Default)]
pub(crate) struct Lines {
    instruments: Vec<InstrumentId>,
    #[cfg(not(test))]
    connecting: Option<crate::service::work_queue::Pending<()>>,
}

impl Lines {
    pub(crate) fn replace(
        &mut self,
        book: &WatchlistQuoteBook,
        instruments: &mut Vec<InstrumentId>,
    ) {
        self.instruments.clear();
        instruments.retain(|i| {
            if i.source != DataSource::Ibkr {
                return true;
            }
            self.instruments.push(i.clone());
            // Do not add hundreds of simultaneous snapshot requests to the
            // sidebar. Its own visible rows can still supply a timed trade.
            false
        });
        self.instruments.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        #[cfg(not(test))]
        crate::service::wiring::tws_gateway()
            .alert_prices
            .replace(book, &self.instruments);
        #[cfg(test)]
        let _ = book;
    }

    pub(crate) fn poll(&mut self, reader: u64) {
        #[cfg(not(test))]
        {
            use crate::service::{notify::Notify, work_queue};
            if self.instruments.is_empty() {
                return;
            }
            if self
                .connecting
                .as_mut()
                .is_some_and(|p| p.poll_or(|| ()).is_some())
            {
                self.connecting = None;
            }
            // Only TWS reports a trade and its timestamp together on tick 375.
            let gateway = crate::service::wiring::tws_gateway();
            if gateway.connected_generation().is_none() {
                if self.connecting.is_none() {
                    self.connecting =
                        Some(work_queue::start_for(DataSource::Ibkr, None, move || {
                            gateway.prepare_alerts();
                        }));
                }
                return;
            }
            for instrument in &self.instruments {
                gateway.live_feed(&ticker(&instrument.symbol), reader, || Notify::new(|| {}));
            }
        }
        #[cfg(test)]
        let _ = reader;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_trades_are_timed_not_poll_snapshots_or_daily_extremes() {
        let now = 1_700_000_000_000;
        let book = WatchlistQuoteBook::default();
        let instrument = InstrumentId::new(DataSource::Ibkr, "BRK.B");
        let routes = Routes::default();
        let updates = book.alerts().listen(
            [instrument.key()].into(),
            crate::service::notify::Notify::new(|| {}),
        );
        let mut lines = Lines::default();
        let mut wanted = vec![
            instrument.clone(),
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
        ];
        lines.replace(&book, &mut wanted);
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].source, DataSource::Binance);
        routes.replace(&book, &lines.instruments);
        for wire in [
            "NaN;2;1700000000000",
            "1;2;0",
            "1;-1;1700000000000",
            "1;2;1700000000001",
            "1;2;",
            "3",
        ] {
            routes.trade("BRK B", wire, now);
        }
        routes.trade("OTHER", "2;5;1700000000000;123;5;true", now);
        assert!(updates.try_recv().is_err());
        for price in [90, 110, 90] {
            routes.trade(
                "BRK B",
                &format!("{price};0;1699999999995;200;92;true"),
                now,
            );
        }
        let trades: Vec<_> = updates
            .try_iter()
            .map(|(key, q, streamed)| {
                assert!(streamed);
                assert_eq!(key, instrument.key());
                assert_eq!(q.timestamp_ms, Some(now - 5));
                q.last.unwrap()
            })
            .collect();
        assert_eq!(trades, [90., 110., 90.]);
        routes.replace(&book, &[]);
        routes.trade("BRK B", "1;2;1700000000000;0;0;true", now);
        assert!(updates.try_recv().is_err());
    }
}
