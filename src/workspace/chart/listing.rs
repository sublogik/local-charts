//! What the workspace's stock charts are listed as (company and exchange), for their headers.
//!
//! The asset list is a download, so a frame only asks the book: a ticker not held yet is fetched on
//! a worker, and the header shows the ticker alone until the answer comes. An answer lasts the
//! session (a company does not change name under a chart); a failure (no key yet, no network) is
//! asked again after `RETRY`, or at once when the Alpaca key changes (a key saved after the first
//! try must not wait out the pause).
//!
//! The same book names the stocks a watchlist holds under their ticker alone (`resolve_rows`), so
//! the sidebar, the picker, the new tab and MCP all read one answer, whether or not the sidebar is
//! drawn.

use super::super::*;
use crate::service::discovery::names;
use crate::service::keychain::key_standing::KeyStamp;
use crate::service::notify::Notify;
use crate::service::work_queue::{self, PendingMap};
use crate::store::watchlist::WatchlistStore;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::search::StockListing;
use local_charts_market_core::InstrumentId;
use std::collections::HashMap;

/// How long a failed lookup is left alone.
const RETRY: Duration = Duration::from_secs(300);
/// How often the watchlists are looked through for stocks that lack their company's name.
const ROWS_CHECK: Duration = Duration::from_secs(1);
/// Lookups under way at once; they share one download, so more would only queue.
const AT_ONCE: usize = 4;

type Answer = Result<Option<StockListing>, ProviderError>;

enum Held {
    Listed(Option<StockListing>),
    Failed(Instant),
}

pub(crate) struct StockListings {
    held: HashMap<String, Held>,
    pending: PendingMap<String, Answer>,
    fetch: fn(DataSource, &str) -> Answer,
    /// How the Alpaca key stood when the book last looked; a change forgets the failures.
    key: Option<KeyStamp>,
    rows_checked: Option<Instant>,
    // Existing chart/header results only. Drawing sync never requests data.
    observed: Vec<(String, String)>,
    ibkr_recents_loaded: bool,
}

impl Default for StockListings {
    fn default() -> Self {
        Self::fetching(crate::service::stock_listing)
    }
}

impl StockListings {
    fn fetching(fetch: fn(DataSource, &str) -> Answer) -> Self {
        Self {
            held: HashMap::new(),
            pending: PendingMap::new(AT_ONCE),
            fetch,
            key: None,
            rows_checked: None,
            observed: Vec::new(),
            ibkr_recents_loaded: false,
        }
    }

    /// Forgets the failures when the key `stamp` describes has changed since the last look: what
    /// failed for want of a key may succeed now.
    fn follow_key(&mut self, stamp: Option<KeyStamp>) {
        if self.key != stamp {
            self.key = stamp;
            self.held.retain(|_, held| !matches!(held, Held::Failed(_)));
        }
    }

    /// Shows the stocks `store` holds under their ticker alone as their company, as far as it is
    /// known (`WatchlistStore::resolve_companies`: in memory, nothing saved or synced), and starts
    /// the lookups for the rest. Looks through the lists at most every `ROWS_CHECK`.
    fn resolve_rows(&mut self, store: &mut WatchlistStore, notify: Option<Notify>) {
        if self
            .rows_checked
            .is_some_and(|at| at.elapsed() < ROWS_CHECK)
        {
            return;
        }
        self.rows_checked = Some(Instant::now());
        let wanted: HashMap<String, InstrumentId> = store
            .lists()
            .iter()
            .flat_map(|list| list.instruments())
            .filter(|item| item.is_named_by_ticker())
            .map(|item| (item.instrument.key(), item.instrument.clone()))
            .collect();
        let companies: HashMap<String, String> = wanted
            .into_iter()
            .filter_map(|(key, instrument)| {
                let listing = self.get(instrument.source, &instrument.symbol, notify.clone())?;
                Some((key, listing.company))
            })
            .collect();
        if !companies.is_empty() {
            store.resolve_companies(&|instrument| companies.get(&instrument.key()).cloned());
        }
    }

    /// What `ticker` is listed as, once it is known; starts the lookup the first time it is asked.
    fn get(
        &mut self,
        source: DataSource,
        ticker: &str,
        notify: Option<Notify>,
    ) -> Option<StockListing> {
        // TWS supplied this description when it matched the contract. There
        // is no second listing endpoint. A newer pick in any tab also wins.
        if source == DataSource::Ibkr {
            return names::stock_company(source, ticker).map(|company| StockListing {
                company,
                // The card reads an actual venue from a full contract id.
                // A bare US SMART ticker carries no primary listing.
                exchange: None,
            });
        }
        self.settle();
        // One entry per source: Alpaca's needs its keys, Yahoo's does not.
        let key = format!("{}:{}", source.watchlist_slug(), ticker.to_uppercase());
        match self.held.get(&key) {
            Some(Held::Listed(listing)) => return listing.clone(),
            Some(Held::Failed(at)) if at.elapsed() < RETRY => return None,
            _ => {}
        }
        let fetch = self.fetch;
        let asked = ticker.to_owned();
        self.pending.start_with(&key, || {
            work_queue::start_for(source, notify, move || fetch(source, &asked))
        });
        None
    }

    /// Takes in the lookups that ended.
    fn settle(&mut self) {
        for (ticker, answer) in self.pending.take_ended() {
            let held = match answer {
                Some(Ok(listing)) => Held::Listed(listing),
                Some(Err(_)) | None => Held::Failed(Instant::now()),
            };
            if let Held::Listed(Some(listing)) = &held
                && let Some(exchange) = &listing.exchange
            {
                self.observed.push((ticker.clone(), exchange.clone()));
            }
            self.held.insert(ticker, held);
        }
    }
}

impl StockListings {
    /// What a lone chart's market is listed as, once known (Pine Studio's preview): the lookup of
    /// `ChartWorkspace::sync_stock_listings` for one market.
    pub(crate) fn of_market(
        &mut self,
        source: DataSource,
        ticker: &str,
        ctx: &egui::Context,
    ) -> Option<StockListing> {
        self.follow_key(crate::service::keychain::api_keys::key_stamp(
            DataSource::Alpaca,
        ));
        source
            .is_named_by_listing(ticker)
            .then(|| self.get(source, ticker, Some(ctx.into())))
            .flatten()
    }
}

impl ChartWorkspace {
    /// Gives every stock chart what its market is listed as, once known.
    pub(in crate::workspace) fn sync_stock_listings(&mut self, ctx: &egui::Context) {
        if !self.listings.ibkr_recents_loaded
            && self
                .charts
                .iter()
                .any(|chart| chart.source == DataSource::Ibkr)
        {
            self.listings.ibkr_recents_loaded = true;
            let recent = crate::ui::chart::picker_kit::recents::load_recents(&lock(&self.store));
            for pick in recent.iter().filter(|pick| pick.source == DataSource::Ibkr) {
                names::restore_ibkr_company(&pick.result());
            }
        }
        self.listings
            .follow_key(crate::service::keychain::api_keys::key_stamp(
                DataSource::Alpaca,
            ));
        self.listings
            .resolve_rows(&mut lock(&self.watchlist), Some(ctx.into()));
        for chart in &mut self.charts {
            let listing = (chart.is_market() && chart.source.is_named_by_listing(&chart.symbol))
                .then(|| {
                    self.listings
                        .get(chart.source, &chart.symbol, Some(ctx.into()))
                })
                .flatten();
            chart.chart.set_listing(listing);
        }
        if !self.listings.observed.is_empty() {
            let mut store = lock(&self.store);
            for (key, exchange) in self.listings.observed.drain(..) {
                store.note_drawing_listing(&key, &exchange);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::work_queue::wait_until;

    fn apple(_: DataSource, _: &str) -> Answer {
        Ok(Some(StockListing {
            company: "Apple Inc.".to_owned(),
            exchange: Some("NASDAQ".to_owned()),
        }))
    }

    fn no_key(_: DataSource, _: &str) -> Answer {
        Err(ProviderError::new(
            DataSource::Alpaca,
            local_charts_market::error::ErrorKind::MissingKey,
        ))
    }

    /// Waits until the lookups under way for `keys` have ended and their answers are taken in. A
    /// failed lookup answers `get` with nothing, as one under way does, so the end is read from the
    /// jobs.
    fn finish(book: &mut StockListings, keys: &[&str]) {
        wait_until("a lookup never ended", || {
            book.settle();
            keys.iter()
                .all(|key| !book.pending.contains(&(*key).to_owned()))
        });
    }

    /// Asks Alpaca for `ticker`, waits for that lookup to end, and answers what the book then says.
    fn ask(book: &mut StockListings, ticker: &str) -> Option<StockListing> {
        book.get(DataSource::Alpaca, ticker, None);
        finish(book, &[&format!("ALPACA:{}", ticker.to_uppercase())]);
        book.get(DataSource::Alpaca, ticker, None)
    }

    #[test]
    fn a_ticker_is_looked_up_once_and_then_held_in_any_case() {
        let mut book = StockListings::fetching(apple);
        assert!(
            book.get(DataSource::Alpaca, "aapl", None).is_none(),
            "the first ask only starts it"
        );
        let listing = ask(&mut book, "AAPL").expect("listed");
        assert_eq!(listing.company, "Apple Inc.");
        assert_eq!(
            book.get(DataSource::Alpaca, "aapl", None),
            Some(listing),
            "held, not asked again"
        );
        assert!(!book.pending.contains(&"ALPACA:AAPL".to_owned()));
    }

    #[test]
    fn a_restored_ibkr_chart_reads_the_exact_saved_pick_without_another_request() {
        use crate::ui::chart::picker_kit::recents::{record_recent, store_recents};
        use crate::workspace::test_support::empty_workspace;
        use local_charts_market::venue::search::SearchResult;

        let mut workspace = empty_workspace(1);
        workspace.listings = StockListings::fetching(apple);
        let ctx = egui::Context::default();
        let source = DataSource::Ibkr;
        let id = "000660@KSE.KRW.71234562";
        let hit = SearchResult::new(source, "000660 — SK hynix · KSE · KRW", id);
        let mut recent = Vec::new();
        assert!(record_recent(&mut recent, &hit));
        store_recents(&lock(&workspace.store), &recent);
        workspace
            .charts
            .push(super::super::Chart::blank(1, id, source));
        workspace.sync_stock_listings(&ctx);
        let card = &workspace.charts[0].chart;
        assert_eq!(card.symbol_name(id, source).as_deref(), Some("SK hynix"));
        assert_eq!(card.symbol_exchange(id, source).as_deref(), Some("KSE"));
        assert!(
            workspace
                .listings
                .get(source, "000660@KSE.KRW.71234563", None)
                .is_none()
        );
        assert!(!workspace.listings.pending.contains(&format!("IBKR:{id}")));
        // A watchlist click or undo can switch markets after headers were
        // synced for this frame. Even then the previous issuer must be gone.
        let chart = &mut workspace.charts[0];
        let before = chart.market_state();
        let other = "000660@KSE.KRW.71234563";
        chart.replace_market(&crate::model::watchlist::WatchlistInstrument::from_market(
            source, "000660", other,
        ));
        assert!(chart.chart.symbol_name(other, source).is_none());
        chart.chart.set_listing(apple(source, other).unwrap());
        chart.swap_market(before);
        assert!(chart.chart.symbol_name(id, source).is_none());
    }

    #[test]
    fn a_failure_is_left_alone_until_the_retry() {
        let mut book = StockListings::fetching(no_key);
        assert!(ask(&mut book, "AAPL").is_none());
        assert!(matches!(
            book.held.get("ALPACA:AAPL"),
            Some(Held::Failed(_))
        ));
        assert!(book.get(DataSource::Alpaca, "AAPL", None).is_none());
        assert!(
            !book.pending.contains(&"ALPACA:AAPL".to_owned()),
            "no new lookup yet"
        );
        book.held.insert(
            "ALPACA:AAPL".to_owned(),
            Held::Failed(Instant::now() - RETRY),
        );
        book.get(DataSource::Alpaca, "AAPL", None);
        assert!(
            book.pending.contains(&"ALPACA:AAPL".to_owned()),
            "asked again"
        );
    }

    #[test]
    fn a_key_saved_after_a_failure_does_not_wait_out_the_retry() {
        let stamp = |revision| KeyStamp {
            configured: Some(false),
            run: 1,
            revision,
        };
        let mut book = StockListings::fetching(no_key);
        book.follow_key(Some(stamp(0)));
        assert!(ask(&mut book, "AAPL").is_none());
        assert!(matches!(
            book.held.get("ALPACA:AAPL"),
            Some(Held::Failed(_))
        ));
        // The same key: the failure stands.
        book.follow_key(Some(stamp(0)));
        assert!(matches!(
            book.held.get("ALPACA:AAPL"),
            Some(Held::Failed(_))
        ));
        // A key was saved: forgotten, so the next ask looks again.
        book.follow_key(Some(stamp(1)));
        assert!(!book.held.contains_key("ALPACA:AAPL"));
        book.get(DataSource::Alpaca, "AAPL", None);
        assert!(book.pending.contains(&"ALPACA:AAPL".to_owned()));
    }

    #[test]
    fn a_stock_saved_by_its_ticker_is_shown_as_its_company_whatever_is_drawn() {
        use crate::model::watchlist::WatchlistInstrument;
        use crate::store::Store;
        use std::sync::{Arc, Mutex};

        let shared: crate::store::SharedStore =
            Arc::new(Mutex::new(Store::open_in_memory().expect("store")));
        let mut store = WatchlistStore::new(shared);
        let favorites = store.favorites();
        let by_ticker = WatchlistInstrument::new(
            InstrumentId::new(DataSource::Alpaca, "AAPL"),
            "AAPL",
            "AAPL",
        );
        let named = WatchlistInstrument::new(
            InstrumentId::new(DataSource::Alpaca, "MSFT"),
            "My Microsoft",
            "MSFT",
        );
        store.add_to_list(favorites, by_ticker).unwrap();
        store.add_to_list(favorites, named).unwrap();
        let yahoo =
            WatchlistInstrument::new(InstrumentId::new(DataSource::Yahoo, "AAPL"), "AAPL", "AAPL");
        store.add_to_list(favorites, yahoo).unwrap();

        let mut book = StockListings::fetching(apple);
        let shown = |store: &WatchlistStore| -> Vec<String> {
            store.lists()[0]
                .instruments()
                .map(|row| row.shown_name().to_owned())
                .collect()
        };
        book.resolve_rows(&mut store, None);
        assert_eq!(
            shown(&store),
            ["AAPL", "My Microsoft", "AAPL"],
            "asked, not answered"
        );
        finish(&mut book, &["ALPACA:AAPL", "YAHOO:AAPL"]);
        book.rows_checked = None;
        book.resolve_rows(&mut store, None);
        assert_eq!(shown(&store), ["Apple Inc.", "My Microsoft", "Apple Inc."]);
        // The row itself is as it was saved.
        assert_eq!(store.lists()[0].instruments().next().unwrap().name, "AAPL");
        // The name a person gave was never asked for.
        assert!(!book.held.contains_key("ALPACA:MSFT"));
        // A Yahoo row is looked up with Yahoo, apart from Alpaca's ticker of the same name.
        assert!(book.held.contains_key("YAHOO:AAPL"));
    }
}
