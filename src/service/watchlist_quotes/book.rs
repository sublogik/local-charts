use crate::model::watchlist::chart_price::ChartObservation;
use crate::model::watchlist::quote::WatchlistQuote;
use local_charts_market_core::InstrumentId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Latest quotes by `InstrumentId::key()`. Nothing here is persisted. A cheap handle:
/// clones share the same quotes, so the coordinator writes and the UI reads.
#[derive(Clone, Default)]
pub struct WatchlistQuoteBook {
    inner: Arc<Inner>,
}

/// How long a workspace's charts count after it last said what they hold. A tab that is not on
/// screen stops updating (unless a script alert watches it) and so stops saying: what its charts
/// held then is no longer the market's price, however fresh it would still read by its own age,
/// and the row's own quote is newer.
const CHART_SEEN_MS: i64 = 3_000;

/// What one workspace's charts hold, by instrument key, and when it last said so.
struct Published {
    seen_ms: AtomicI64,
    held: HashMap<String, ChartObservation>,
}

#[derive(Default)]
struct Inner {
    alerts: crate::service::alert::inbox::Inbox,
    quotes: RwLock<HashMap<String, WatchlistQuote>>,
    /// What each workspace's charts hold, by workspace: a row reads it from whichever window it
    /// is drawn in.
    charted: RwLock<HashMap<u64, Published>>,
    revision: AtomicU64,
    /// The status bar samples on the workspace heartbeat. An update only it
    /// requested is still published, without waking every chart window.
    repaint_revision: AtomicU64,
}

impl WatchlistQuoteBook {
    pub(crate) fn alerts(&self) -> &crate::service::alert::inbox::Inbox {
        &self.inner.alerts
    }

    pub fn get(&self, instrument: &InstrumentId) -> Option<WatchlistQuote> {
        self.get_by_key(&instrument.key())
    }

    pub fn get_by_key(&self, key: &str) -> Option<WatchlistQuote> {
        self.inner.quotes.read().ok()?.get(key).cloned()
    }

    /// Only these markets can change price on the clock alone. Include observations
    /// from idle tabs too, since the same price can become current again on return.
    pub(crate) fn has_chart(&self, instrument: &InstrumentId) -> bool {
        let key = instrument.key();
        local_charts_market_core::lock::read(&self.inner.charted)
            .values()
            .any(|published| published.held.contains_key(&key))
    }

    /// The quote a watchlist row shows: the book's, at the price a chart of the market shows
    /// while one, in any window, has it current (see [`ChartObservation::is_present`] and
    /// [`WatchlistQuote::at_chart_price`]). The quote in the book, which alerts and the MCP read,
    /// is not changed.
    pub fn get_at_chart(&self, instrument: &InstrumentId, now_ms: i64) -> Option<WatchlistQuote> {
        let key = instrument.key();
        let quote = self.get_by_key(&key)?;
        let Ok(charted) = self.inner.charted.read() else {
            return Some(quote);
        };
        let market = (instrument.symbol.as_str(), instrument.source);
        // Of several charts of one market, the one answered last.
        let newest = charted
            .values()
            .filter(|published| now_ms - published.seen_ms.load(Ordering::Relaxed) <= CHART_SEEN_MS)
            .filter_map(|published| published.held.get(&key))
            .filter(|observed| observed.is_present(market, now_ms))
            .max_by_key(|observed| observed.provided_ms);
        Some(match newest {
            Some(observed) => quote.at_chart_price(market, observed.price, observed.provided_ms),
            None => quote,
        })
    }

    /// Says what the charts of `workspace` hold at `now_ms`. Called every frame the workspace
    /// updates, so a reading unchanged takes no write lock.
    pub fn observe_charts(
        &self,
        workspace: u64,
        observed: HashMap<String, ChartObservation>,
        now_ms: i64,
    ) {
        if let Ok(charted) = self.inner.charted.read()
            && charted
                .get(&workspace)
                .map_or(observed.is_empty(), |published| published.held == observed)
        {
            if let Some(published) = charted.get(&workspace) {
                published.seen_ms.store(now_ms, Ordering::Relaxed);
            }
            return;
        }
        let Ok(mut charted) = self.inner.charted.write() else {
            return;
        };
        if observed.is_empty() {
            charted.remove(&workspace);
        } else {
            charted.insert(
                workspace,
                Published {
                    seen_ms: AtomicI64::new(now_ms),
                    held: observed,
                },
            );
        }
        // A row or a tab showing a chart's price changed with it: sorted lists re-sort and every
        // window repaints, as for a new quote.
        self.inner.revision.fetch_add(1, Ordering::AcqRel);
    }

    /// Bumps whenever any quote changes, so a sorted list knows when to re-sort.
    pub fn revision(&self) -> u64 {
        self.inner.revision.load(Ordering::Acquire)
    }

    pub(super) fn repaint_revision(&self) -> u64 {
        self.inner.repaint_revision.load(Ordering::Acquire)
    }

    /// Forgets quotes nobody asks for any more. Returns whether any was held.
    pub fn remove(&self, keys: &[String]) -> bool {
        let Ok(mut quotes) = self.inner.quotes.write() else {
            return false;
        };
        let before = quotes.len();
        for key in keys {
            quotes.remove(key);
        }
        let changed = quotes.len() != before;
        if changed {
            self.inner.repaint_revision.fetch_add(1, Ordering::AcqRel);
            self.inner.revision.fetch_add(1, Ordering::AcqRel);
        }
        changed
    }

    /// Replaces quotes for the given keys; an unchanged quote does not count as a change.
    /// Returns whether anything changed.
    #[cfg(test)]
    pub fn apply(&self, updates: HashMap<String, WatchlistQuote>) -> bool {
        self.apply_for(updates, |_| true)
    }

    pub(super) fn apply_for(
        &self,
        updates: HashMap<String, WatchlistQuote>,
        wakes: impl Fn(&str) -> bool,
    ) -> bool {
        let Ok(mut quotes) = self.inner.quotes.write() else {
            return false;
        };
        let mut changed = false;
        let mut wake = false;
        let apply = |(key, quote): (String, WatchlistQuote)| {
            if quotes.get(&key) != Some(&quote) {
                wake |= wakes(&key);
                self.alerts().snapshot(&key, &quote);
                quotes.insert(key, quote);
                changed = true;
            }
        };
        // The first matching market spends a one-shot list alert. Use the same key order
        // as the alert engine for a simultaneous batch. Trades arrive separately in wire order.
        if updates.len() > 1 && self.alerts().active() {
            let mut batch: Vec<_> = updates.into_iter().collect();
            batch.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
            batch.into_iter().for_each(apply);
        } else {
            updates.into_iter().for_each(apply);
        }
        if wake {
            self.inner.repaint_revision.fetch_add(1, Ordering::AcqRel);
        }
        if changed {
            self.inner.revision.fetch_add(1, Ordering::AcqRel);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::quote::Freshness;
    use local_charts_market_core::DataSource;

    fn quote(last: f64) -> WatchlistQuote {
        WatchlistQuote {
            last: Some(last),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        }
    }

    #[test]
    fn clones_share_quotes_and_unchanged_writes_do_not_bump_the_revision() {
        let book = WatchlistQuoteBook::default();
        let reader = book.clone();
        let id = InstrumentId::new(DataSource::Binance, "btcusdt");
        assert!(reader.get(&id).is_none());

        let update = || HashMap::from([(id.key(), quote(1.0))]);
        assert!(book.apply(update()));
        assert_eq!(reader.get(&id).and_then(|quote| quote.last), Some(1.0));
        assert_eq!(reader.revision(), 1);

        assert!(!book.apply(update()), "same quote again is not a change");
        assert_eq!(reader.revision(), 1);

        assert!(book.apply(HashMap::from([(id.key(), quote(2.0))])));
        assert_eq!(reader.revision(), 2);
    }

    /// A chart's price moves a row or a tab as a quote does, so every window repaints and sorted
    /// lists re-sort; the same reading again changes nothing.
    #[test]
    fn a_chart_reading_bumps_the_revision_only_when_it_changes() {
        use crate::model::watchlist::chart_price::ChartObservation;
        use local_charts_market_core::market::session::SessionMode;
        let book = WatchlistQuoteBook::default();
        let reading = |price| {
            HashMap::from([(
                "k".to_owned(),
                ChartObservation {
                    price,
                    provided_ms: 1,
                    bar_close_ms: 1,
                    poll_ms: 1,
                    session: SessionMode::Regular,
                },
            )])
        };
        book.observe_charts(1, reading(10.0), 0);
        let revision = book.revision();
        book.observe_charts(1, reading(10.0), 0);
        assert_eq!(book.revision(), revision);
        book.observe_charts(1, reading(11.0), 0);
        assert_eq!(book.revision(), revision + 1);
        book.observe_charts(1, HashMap::new(), 0);
        assert_eq!(book.revision(), revision + 2);
        book.observe_charts(1, HashMap::new(), 0);
        assert_eq!(book.revision(), revision + 2);
    }

    #[test]
    fn removing_forgets_quotes_and_bumps_the_revision_only_when_one_was_held() {
        let book = WatchlistQuoteBook::default();
        let id = InstrumentId::new(DataSource::Binance, "BTCUSDT");
        book.apply(HashMap::from([(id.key(), quote(1.0))]));
        let revision = book.revision();
        assert!(!book.remove(&["BINANCE:ETHUSDT".to_owned()]));
        assert_eq!(book.revision(), revision);
        assert!(book.remove(&[id.key()]));
        assert!(book.get(&id).is_none());
        assert_eq!(book.revision(), revision + 1);
    }

    #[test]
    fn alert_snapshots_follow_market_key_order_without_reordering_streamed_trades() {
        let book = WatchlistQuoteBook::default();
        let keys: Vec<_> = (0..24).map(|n| format!("K{n:02}")).collect();
        let inbox = book.alerts().listen(
            keys.iter().cloned().collect(),
            crate::service::notify::Notify::new(|| {}),
        );
        let batch = || {
            keys.iter()
                .rev()
                .map(|key| (key.clone(), quote(105.)))
                .collect()
        };
        book.apply(batch());
        let order: Vec<_> = inbox
            .try_iter()
            .map(|(key, _, streamed)| {
                assert!(!streamed);
                key
            })
            .collect();
        assert_eq!(order, keys);
        book.apply(batch());
        assert!(inbox.try_recv().is_err(), "unchanged prices are silent");
        book.alerts().send("K21", &quote(100.));
        book.alerts().send("K01", &quote(110.));
        book.alerts().send("K21", &quote(99.));
        let order: Vec<_> = inbox
            .try_iter()
            .map(|(key, _, streamed)| {
                assert!(streamed);
                key
            })
            .collect();
        assert_eq!(order, ["K21", "K01", "K21"]);
    }

    #[test]
    fn lookup_is_case_insensitive_where_the_provider_is() {
        let book = WatchlistQuoteBook::default();
        book.apply(HashMap::from([(
            InstrumentId::new(DataSource::Binance, "BTCUSDT").key(),
            quote(5.0),
        )]));
        assert!(
            book.get(&InstrumentId::new(DataSource::Binance, "btcusdt"))
                .is_some()
        );
    }
}
