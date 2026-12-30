//! The feed owns conversion, demand and the worker generation check. Use the
//! host's valuation cache for the immutable ledger and projection. The bar,
//! pages, detail sheet and exports share the tab's presentation of that result.

use super::*;
use crate::host::portfolio::valuation::ValuationMemo;
use crate::model::portfolio::accounting::stale_from;
use crate::model::portfolio::history::INTRADAY_STEP_MS;
use crate::model::portfolio::statistics::{PnlBar, PortfolioStatistics, pnl_bars};
use crate::model::portfolio::{PortfolioError, PortfolioHolding};
use crate::service::notify::Notify;
use crate::service::portfolio::quotes::PortfolioFxRates;
use crate::service::watchlist_quotes::{QuoteAccess, WatchlistQuoteBook};
use crate::ui::portfolio::repaint::Destination;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

// Same cadence as PortfolioQuoteFeed. A changed ledger never waits behind a tick.
const TICK: Duration = Duration::from_secs(2);
const SETTLE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Basis {
    revision: u64,
    // Selecting a portfolio alone doesn't replace the host's ledger.
    selected: Option<u64>,
    currency: PortfolioCurrency,
}

#[derive(Clone)]
pub(super) struct Valuation {
    pub state: PortfolioQuoteState,
    pub holdings: Arc<Vec<PortfolioHolding>>,
    pub stats: PortfolioStatistics,
    pub bars: (Vec<PnlBar>, f64),
    pub error: Option<PortfolioError>,
    pub net: f64,
    pub stale: bool,
    as_of: i64,
    next_age: Option<i64>,
    pub prices: HashMap<u64, Projection>,
    transactions: Arc<Vec<PortfolioTransaction>>,
}

impl Valuation {
    pub fn transactions(&self) -> &[PortfolioTransaction] {
        &self.transactions
    }
    fn new(
        state: PortfolioQuoteState,
        memo: &mut ValuationMemo,
        host: &PortfolioHost,
        ids: &HashSet<u64>,
        now: i64,
    ) -> Self {
        let priced = memo.get(&host.ledger(), state.projection.as_ref(), ids, now);
        let transactions = Arc::clone(priced.transactions());
        // Until conversion succeeds the original rows are still editable.
        // None of their native-currency amounts belong under the new unit.
        let Some(projection) = state.projection.as_ref() else {
            let stats = PortfolioStatistics::new(&[], &[], &[]);
            return Self {
                state,
                holdings: Arc::default(),
                bars: pnl_bars(&stats.asset_results),
                stats,
                error: None,
                net: 0.,
                stale: false,
                as_of: now,
                next_age: None,
                prices: HashMap::new(),
                transactions,
            };
        };
        let holdings = Arc::clone(&priced.holdings);
        let stats = PortfolioStatistics::with_closed(
            &holdings,
            priced.closed(),
            &projection.history,
            &transactions,
        );
        let prices = transactions
            .iter()
            .map(|t| {
                (
                    t.id,
                    Projection {
                        price: t.price,
                        fee: t.fee,
                    },
                )
            })
            .collect();
        Self {
            stale: holdings.iter().any(|h| h.is_price_stale),
            as_of: now,
            next_age: projection
                .quotes
                .values()
                .map(stale_from)
                .filter(|&t| t > now)
                .min(),
            state,
            holdings,
            bars: pnl_bars(&stats.asset_results),
            stats,
            error: priced.error().cloned(),
            net: priced.net_contributions(),
            prices,
            transactions,
        }
    }

    // A price can become stale without any worker or ledger change. This is
    // the only time-dependent output of accounting::holdings_and_closed.
    fn age(value: &mut Arc<Self>, ctx: &egui::Context, now: i64) -> bool {
        let mut changed = false;
        if now < value.as_of || value.next_age.is_some_and(|t| now >= t) {
            let value = Arc::make_mut(value);
            value.as_of = now;
            value.next_age = None;
            if let Some(p) = &value.state.projection {
                value.stale = false;
                for h in Arc::make_mut(&mut value.holdings) {
                    if let Some(quote) = p.quotes.get(&h.asset.key) {
                        let at = stale_from(quote);
                        let stale = now >= at;
                        changed |= h.is_price_stale != stale;
                        h.is_price_stale = stale;
                        if !stale {
                            value.next_age = Some(at.min(value.next_age.unwrap_or(i64::MAX)));
                        }
                    }
                    value.stale |= h.is_price_stale;
                }
            }
        }
        if let Some(next) = value.next_age {
            ctx.request_repaint_after(Duration::from_millis(next.saturating_sub(now) as u64));
        }
        changed
    }
}

#[derive(Default)]
pub(super) struct Cache {
    memo: ValuationMemo,
    book: Option<WatchlistQuoteBook>,
    changed: Arc<AtomicBool>,
    target: Destination,
    basis: Option<Basis>,
    book_revision: Option<u64>,
    refresh: Option<Instant>,
    settle: Option<Instant>,
    value: Option<Arc<Valuation>>,
    counts: Option<(u64, HashMap<u64, (usize, usize)>)>,
    // Price ticks alone need no new transaction index or intraday replay.
    pub version: u64,
    pub publication: u64,
}

pub(super) struct Request<'a> {
    pub id: u64,
    pub host: &'a PortfolioHost,
    pub ids: &'a HashSet<u64>,
    pub currency: PortfolioCurrency,
    pub now: i64,
}

impl Cache {
    pub fn counts(&mut self, host: &PortfolioHost) -> &HashMap<u64, (usize, usize)> {
        if self
            .counts
            .as_ref()
            .is_none_or(|(revision, _)| *revision != host.revision())
        {
            let mut counts = HashMap::new();
            let mut distinct = HashSet::new();
            for tx in &host.snapshot().transactions {
                let entry = counts.entry(tx.portfolio_id).or_insert((0, 0));
                entry.0 += 1;
                if distinct.insert((tx.portfolio_id, &tx.asset.key)) {
                    entry.1 += 1;
                }
            }
            self.counts = Some((host.revision(), counts));
        }
        &self.counts.as_ref().unwrap().1
    }

    pub fn has_transactions(&mut self, host: &PortfolioHost, ids: &HashSet<u64>) -> bool {
        let counts = self.counts(host);
        ids.iter().any(|id| counts.contains_key(id))
    }

    pub fn converting(&self) -> bool {
        self.value
            .as_ref()
            .is_some_and(|v| v.state.is_updating && v.state.projection.is_none())
    }

    #[cfg(test)]
    pub(super) fn refresh_now(&mut self) {
        self.refresh = None;
        self.book_revision = None;
    }

    pub fn clear(&mut self) {
        self.memo = ValuationMemo::default();
        self.basis = None;
        self.value = None;
    }

    /// Hold a recorded worker result still while the gallery exercises the full tab.
    #[cfg(test)]
    pub(super) fn show_fixture(
        &mut self,
        host: &PortfolioHost,
        state: PortfolioQuoteState,
        now: i64,
    ) {
        let snapshot = host.snapshot();
        self.value = Some(Arc::new(Valuation::new(
            state,
            &mut self.memo,
            host,
            &portfolio_scope(snapshot),
            now,
        )));
        self.version += 1;
        self.publication += 1;
        self.settle = None;
        self.changed.store(false, Ordering::Release);
        self.refresh = Some(Instant::now() + Duration::from_secs(60));
    }

    fn connect(&mut self, ctx: &egui::Context, feed: &mut PortfolioQuoteFeed) {
        // LocalCharts installs its shared QuoteAccess in the egui context at
        // startup. Use the same book and coordinator, with a tab-local wake
        // so a worker publishing after update is never missed.
        let access = ctx.data(|d| d.iter_temp_by_type::<QuoteAccess>().next().cloned());
        let Some(access) = access else {
            return;
        };
        let changed = self.changed.clone();
        let ctx = ctx.clone();
        let target = self.target.clone();
        let wake = Arc::new(move || {
            changed.store(true, Ordering::Release);
            target.repaint(&ctx);
        });
        *feed = PortfolioQuoteFeed::new(
            access.book.clone(),
            access.coordinator,
            feed.fx_rates(),
            wake,
        );
        self.book = Some(access.book);
        self.basis = None;
    }

    pub fn read(
        &mut self,
        ctx: &egui::Context,
        feed: &mut PortfolioQuoteFeed,
        request: Request<'_>,
    ) -> Arc<Valuation> {
        let Request {
            id,
            host,
            ids,
            currency,
            now,
        } = request;
        self.target.follow(ctx.viewport_id());
        if self.book.is_none() {
            self.connect(ctx, feed);
        }
        let snapshot = host.snapshot();
        let basis = Basis {
            revision: host.revision(),
            selected: snapshot.selected_portfolio_id,
            currency,
        };
        let changed = self.basis != Some(basis);
        let book = self.book.as_ref().map(WatchlistQuoteBook::revision);
        let tick = book != self.book_revision || book.is_none();
        let time = Instant::now();

        let settle = self.settle.is_some_and(|at| at <= time);
        let update = changed || settle || (tick && self.refresh.is_none_or(|at| at <= time));
        if update {
            feed.update(id, &host.ledger(), ids, currency, true, now);
            self.basis = Some(basis);
            self.book_revision = book;
            if changed {
                self.settle = Some(Instant::now() + SETTLE);
            } else if settle {
                self.settle = None;
            }
            self.refresh = Some(Instant::now() + TICK);
        } else {
            feed.renew(id);
            if tick && let Some(at) = self.refresh {
                ctx.request_repaint_after(at.saturating_duration_since(time));
            }
        }
        let published = self.changed.swap(false, Ordering::AcqRel);
        // update can synchronously clear an error, start a new selection,
        // or defer a tick. A deferred tick has no worker to wake us.
        if update || published {
            let mut state = feed.state();
            if state.refresh_pending {
                self.book_revision = None;
                // Scheduling alone doesn't change any displayed figure.
                state.refresh_pending = false;
            }
            if state.projection.is_some() {
                self.settle = None;
            }
            let same = !changed && self.value.as_ref().is_some_and(|v| v.state == state);
            if !same {
                let next = Valuation::new(state, &mut self.memo, host, ids, now);
                if changed
                    || self.value.as_ref().is_none_or(|prev| {
                        !Arc::ptr_eq(&prev.transactions, &next.transactions)
                            && prev.transactions() != next.transactions()
                            || prev.state.projection.is_some() != next.state.projection.is_some()
                    })
                {
                    self.version = self.version.wrapping_add(1);
                }
                self.publication = self.publication.wrapping_add(1);
                self.value = Some(Arc::new(next));
            }
        }
        if let Some(at) = self.settle {
            ctx.request_repaint_after(at.saturating_duration_since(time));
        }
        let value = self
            .value
            .as_mut()
            .expect("a first read always has a new basis");
        if Valuation::age(value, ctx, now) {
            self.publication = self.publication.wrapping_add(1);
        }
        // The quote coordinator wakes the root. A quiet tab needs its own frame
        // before its three-second lease expires, even after valuation settles.
        ctx.request_repaint_after(Duration::from_secs(1));
        value.clone()
    }
}

#[derive(Default)]
pub(super) struct Intraday {
    feed: IntradayFeed,
    request: Option<IntradayRequest>,
    version: u64,
    refreshed: Option<i64>,
    changed: Arc<AtomicBool>,
    target: Destination,
    points: Arc<Vec<PortfolioSnapshot>>,
}

impl Intraday {
    #[cfg(test)]
    pub(super) fn is_working(&self) -> bool {
        self.feed.is_working()
    }

    pub fn points(
        &mut self,
        ctx: &egui::Context,
        version: u64,
        request: impl FnOnce() -> IntradayRequest,
        fx: &Arc<dyn PortfolioFxRates>,
        now: i64,
    ) -> &[PortfolioSnapshot] {
        if self.request.is_none() || self.version != version {
            let request = request();
            if self.request.as_ref().is_none_or(|held| {
                held.portfolios != request.portfolios
                    || held.reporting_currency != request.reporting_currency
                    || held.transactions != request.transactions
            }) {
                // IntradayFeed returns its previous points while recomputing.
                // Never show another portfolio's history even for one frame.
                *self = Self {
                    request: Some(request),
                    ..Default::default()
                };
            }
            self.version = version;
        }
        if self
            .request
            .as_ref()
            .unwrap()
            .portfolios
            .iter()
            .any(|(_, base)| *base != PortfolioCurrency::Usd)
        {
            return &[];
        }
        self.target.follow(ctx.viewport_id());
        let bucket = |t: i64| t.div_euclid(INTRADAY_STEP_MS);
        const FRESH_MS: i64 = 300_000;
        let due = self
            .refreshed
            .is_none_or(|at| bucket(at) != bucket(now) || now < at || now - at >= FRESH_MS);
        if self.changed.swap(false, Ordering::AcqRel) || due {
            let ctx = ctx.clone();
            let target = self.target.clone();
            let changed = self.changed.clone();
            let wake = Notify::new(move || {
                changed.store(true, Ordering::Release);
                target.repaint(&ctx);
            });
            self.points = self
                .feed
                .points(wake, self.request.as_ref().unwrap(), fx, now);
            if due {
                self.refreshed = Some(now);
            }
        }
        let next = (self.refreshed.unwrap() + FRESH_MS).min((bucket(now) + 1) * INTRADAY_STEP_MS);
        ctx.request_repaint_after(Duration::from_millis((next - now).max(1) as u64));
        &self.points
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
    use crate::service::portfolio::quotes::instrument_for;
    use crate::service::work_queue::wait_until;
    use crate::ui::render_tests::Screen;

    fn read(
        tab: &mut PortfolioTab,
        host: &PortfolioHost,
        screen: &Screen,
        now: i64,
    ) -> Arc<Valuation> {
        tab.valuation.read(
            &screen.ctx,
            &mut tab.quote_feed,
            Request {
                id: tab.id,
                host,
                ids: &portfolio_scope(host.snapshot()),
                currency: tab.reporting_currency,
                now,
            },
        )
    }

    fn ready(tab: &mut PortfolioTab, host: &PortfolioHost, screen: &Screen) -> Arc<Valuation> {
        wait_until("new prices", || {
            read(tab, host, screen, now_ms()).state.projection.is_some()
        });
        read(tab, host, screen, now_ms())
    }

    #[test]
    fn quiet_window_portfolio_renews_without_a_price_tick() {
        use crate::service::watchlist_quotes::{SIDEBAR_LEASE_MS, WatchlistQuoteCoordinator};
        let mut screen = Screen::new(egui::vec2(800., 600.));
        let (mut tab, mut host, book) = fixture(&screen.ctx, 1);
        // The fixture uses an index. The offline venue would replace its price
        // with an unsupported notice, waking the tab for a deferred revision.
        // Use a polled listing and seed a quote before anyone asks for it.
        let mut ledger = host.snapshot().clone();
        let asset = &mut ledger.transactions[0].asset;
        let quote = book.get(&instrument_for(asset)).unwrap();
        asset.source = local_charts_market_core::DataSource::Yahoo;
        asset.key = instrument_for(asset).key();
        book.apply([(asset.key.clone(), quote)].into());
        host.store()
            .lock()
            .unwrap()
            .save_portfolio_ledger(&ledger)
            .unwrap();
        host.reload();
        let seeded = book.revision();
        let coordinator = WatchlistQuoteCoordinator::offline(book.clone());
        crate::ui::chart::symbol_picker::install_quotes(
            &screen.ctx,
            QuoteAccess {
                book,
                coordinator: coordinator.clone(),
            },
        );
        ready(&mut tab, &host, &screen);
        assert_eq!(tab.valuation.book_revision, Some(seeded));
        assert_eq!(tab.valuation.book.as_ref().unwrap().revision(), seeded);
        let viewport = egui::ViewportId::from_hash_of("portfolio");
        let mut frame = || {
            let output = screen.run_in(viewport, Vec::new(), |ui| {
                tab.valuation.read(
                    ui.ctx(),
                    &mut tab.quote_feed,
                    Request {
                        id: tab.id,
                        host: &host,
                        ids: &portfolio_scope(host.snapshot()),
                        currency: tab.reporting_currency,
                        now: now_ms(),
                    },
                );
            });
            output.viewport_output[&viewport].repaint_delay
        };
        // Ignore first-paint requests, then inspect the child, not the root.
        for _ in 0..4 {
            frame();
        }
        let delay = frame();
        assert!(coordinator.has_subscriptions());
        assert!(
            delay < Duration::from_millis(SIDEBAR_LEASE_MS as u64),
            "a settled portfolio loses its quotes before its next frame ({delay:?})"
        );
    }

    #[test]
    fn a_hidden_portfolio_stops_quotes_then_resumes_without_a_new_tick() {
        let screen = Screen::new(egui::vec2(800., 600.));
        let (mut tab, host, _) = fixture(&screen.ctx, 1);
        let coordinator = screen.ctx.data(|d| {
            d.iter_temp_by_type::<QuoteAccess>()
                .next()
                .unwrap()
                .coordinator
                .clone()
        });
        ready(&mut tab, &host, &screen);
        assert!(coordinator.has_subscriptions());
        coordinator.expire_hidden_views();
        assert!(!coordinator.has_subscriptions());
        read(&mut tab, &host, &screen, now_ms());
        assert!(coordinator.has_subscriptions());
    }

    #[test]
    fn missing_exchange_rates_keep_the_original_row_editable_without_relabelling_amounts() {
        let screen = Screen::new(egui::vec2(800., 600.));
        let (_, host, _) = fixture(&screen.ctx, 1);
        let ledger = host.snapshot();
        let original = &ledger.transactions[0];
        assert!(original.price.is_some());
        for error in [None, Some("EUR rate missing".to_owned())] {
            let state = PortfolioQuoteState {
                is_updating: error.is_none(),
                error,
                ..Default::default()
            };
            let value = Valuation::new(
                state,
                &mut ValuationMemo::default(),
                &host,
                &portfolio_scope(ledger),
                now_ms(),
            );
            assert_eq!(value.transactions(), &ledger.transactions);
            assert!(value.prices.is_empty());
            assert!(value.holdings.is_empty());
            assert_eq!(value.stats.cost_basis, 0.);
            assert_eq!(value.net, 0.);
        }
    }

    #[test]
    fn the_same_frame_reuses_its_valuation_until_the_selection_currency_or_ledger_changes() {
        let screen = Screen::new(egui::vec2(1100., 660.));
        let (mut tab, mut host, _) = fixture(&screen.ctx, 8);
        let mut snapshot = host.snapshot().clone();
        let mut second = snapshot.portfolios[0].clone();
        second.id = 2;
        second.name = "Income".into();
        snapshot.portfolios.push(second);
        snapshot.transactions[0].portfolio_id = 2;
        host.store()
            .lock()
            .unwrap()
            .save_portfolio_ledger(&snapshot)
            .unwrap();
        host.reload();
        let first = ready(&mut tab, &host, &screen);
        assert_eq!(first.transactions().len(), 7);
        assert_eq!(first.stats.total_value, 875.);
        let revision = host.revision();
        for _ in 0..8 {
            let next = read(&mut tab, &host, &screen, now_ms());
            assert!(
                Arc::ptr_eq(&first, &next),
                "idle frames must not revalue the ledger"
            );
        }
        host.select(Some(2)).unwrap();
        assert_eq!(host.revision(), revision);
        let next = read(&mut tab, &host, &screen, now_ms());
        assert_eq!(
            next.transactions().len(),
            1,
            "must never flash the previous selection"
        );
        let second = ready(&mut tab, &host, &screen);
        assert_eq!(second.stats.total_value, 125.);
        tab.reporting_currency = PortfolioCurrency::Eur;
        let eur = ready(&mut tab, &host, &screen);
        assert_eq!(eur.stats.total_value, 100.);
        // A sync can edit a transaction without changing the ledger's size.
        let mut synced = host.snapshot().clone();
        let edited = synced
            .transactions
            .iter_mut()
            .find(|t| t.portfolio_id == 2)
            .unwrap();
        edited.quantity = 3.;
        host.store()
            .lock()
            .unwrap()
            .save_portfolio_ledger(&synced)
            .unwrap();
        host.reload();
        let updated = ready(&mut tab, &host, &screen);
        assert_eq!(updated.stats.total_value, 300.);
        assert_eq!(updated.stats.fees_paid, 0.20);
        assert_eq!(first.stats.total_value, 875.);
        host.select(None).unwrap();
        let all = ready(&mut tab, &host, &screen);
        assert_eq!(all.stats.total_value, 1000.);
        assert_eq!(all.transactions().len(), 8);
    }

    #[test]
    fn price_ticks_publish_without_reindexing_and_age_without_another_tick() {
        let screen = Screen::new(egui::vec2(1100., 660.));
        let (mut tab, host, book) = fixture(&screen.ctx, 1);
        let first = ready(&mut tab, &host, &screen);
        let version = tab.valuation.version;
        let key = instrument_for(&first.transactions()[0].asset).key();
        let at = now_ms();
        // Force the feed to defer a tick. The page must still pick it up
        // after the interval, even if there are no more price changes.
        tab.valuation.refresh = None;
        let price = WatchlistQuote {
            last: Some(150.),
            timestamp_ms: Some(at),
            freshness: Freshness::Live,
            ..Default::default()
        };
        let deadline = Instant::now() + TICK * 3;
        wait_until("book changed", || {
            assert!(
                Instant::now() < deadline,
                "deferred price never reached the page"
            );
            book.apply(HashMap::from([(key.clone(), price.clone())]));
            read(&mut tab, &host, &screen, at).stats.total_value == 150.
        });
        assert_eq!(tab.valuation.version, version);
        assert!(!read(&mut tab, &host, &screen, at + 300_000).holdings[0].is_price_stale);
        let published = tab.valuation.publication;
        assert!(read(&mut tab, &host, &screen, at + 300_001).holdings[0].is_price_stale);
        assert_ne!(
            tab.valuation.publication, published,
            "the cached holdings rows must age too"
        );
        assert!(!read(&mut tab, &host, &screen, at).holdings[0].is_price_stale);
    }
}
