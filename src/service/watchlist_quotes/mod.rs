//! Watchlist prices, kept current for the markets the visible sidebars show.
//!
//! Sidebars say which markets they need and whether they are on screen
//! (`set_demand`); the coordinator merges those needs by market, polls each source
//! once per round in a background thread, and feeds one shared ticker socket per streamed source
//! (a source whose account allows one connection, Alpaca's, is on the shared trade hub instead:
//! the engine only says which rows are selected, `service::live::trades`). Quotes
//! land in a `WatchlistQuoteBook` the UI reads; a repaint callback fires when any
//! quote changes. Nothing here touches the database or the egui types.

mod book;
mod engine;
#[cfg(test)]
mod live_tests;
mod login;
pub(in crate::service) mod provider;
pub(in crate::service) mod quote_stream;

pub use book::WatchlistQuoteBook;
pub use engine::Config;
pub(crate) use engine::SIDEBAR_LEASE_MS;
use local_charts_market_core::lock::lock;
pub use provider::QuoteProvider;
#[cfg(test)]
pub use provider::Supply;

use crate::clock::now_ms;
use crate::model::alert::AlertProviderHealth;
use crate::service::live::trades::{self, TradeFeed, Want};
use crate::service::notify::Notify;
use crate::service::venues;
use engine::Engine;
use local_charts_market::venue::streams::{QuoteStream, StreamTick};
use local_charts_market_core::{DataSource, InstrumentId};
use login::LoginWatch;
use provider::LiveProvider;
use quote_stream::QuoteSocket;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the loop drains the tick channel: a busy feed becomes a few updates a second per
/// product.
const TICK: Duration = Duration::from_millis(250);

/// How often it does while the watchlist has a row on a shared trade socket
/// (`QuoteStream::named_only`): a stock's trades show as they come, up to twenty book and repaint
/// updates a second. Every other feed keeps the slower pace, so a watchlist of coins costs no more
/// than it did.
const FOCUSED_TICK: Duration = Duration::from_millis(50);

#[derive(Clone)]
pub struct WatchlistQuoteCoordinator {
    inner: Arc<CoordinatorInner>,
}

struct CoordinatorInner {
    engine: Arc<Mutex<Engine>>,
    shutdown: Arc<AtomicBool>,
}

/// The live quote feed the app already runs for its watchlists. Cheap to clone and safe to use
/// from any thread: asking for a market's quote is a short lock on the coordinator, never a
/// workspace or the store.
#[derive(Clone)]
pub struct QuoteAccess {
    pub book: WatchlistQuoteBook,
    pub coordinator: WatchlistQuoteCoordinator,
}

impl WatchlistQuoteCoordinator {
    /// A real book and lease map, without a background loop or live ports.
    #[cfg(test)]
    pub(crate) fn offline(book: WatchlistQuoteBook) -> Self {
        let ports = local_charts_market::ports::fakes::Rig::new();
        let venues = local_charts_market::venues::Venues::new(&ports.context());
        let provider = LiveProvider::over(&venues, |_, _| unreachable!());
        Self {
            inner: Arc::new(CoordinatorInner {
                engine: Arc::new(Mutex::new(Engine::new(book, Config::default(), &provider))),
                shutdown: Arc::new(AtomicBool::new(false)),
            }),
        }
    }

    /// Starts the background loop. `repaint` is called (from that thread) whenever a
    /// quote changed.
    pub fn new(book: WatchlistQuoteBook, repaint: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::with_provider(
            book,
            repaint,
            Arc::new(LiveProvider::app()),
            Config::default(),
        )
    }

    pub fn with_provider(
        book: WatchlistQuoteBook,
        repaint: Arc<dyn Fn() + Send + Sync>,
        provider: Arc<dyn QuoteProvider>,
        config: Config,
    ) -> Self {
        let engine = Arc::new(Mutex::new(Engine::new(
            book.clone(),
            config,
            provider.as_ref(),
        )));
        let shutdown = Arc::new(AtomicBool::new(false));
        {
            let (engine, book, shutdown) =
                (Arc::clone(&engine), book.clone(), Arc::clone(&shutdown));
            std::thread::spawn(move || run(&engine, &book, &provider, &repaint, &shutdown));
        }
        Self {
            inner: Arc::new(CoordinatorInner { engine, shutdown }),
        }
    }

    /// What `owner` (a window's sidebar) needs now. A hidden sidebar keeps its place
    /// but asks for nothing until it is visible again.
    pub fn set_demand(&self, owner: u64, instruments: Vec<InstrumentId>, visible: bool) {
        lock(&self.inner.engine).update(owner, instruments, visible, now_ms());
    }

    /// Like `set_demand`, for a workspace's sidebar. The demand also lapses when the
    /// sidebar stops asking for `SIDEBAR_LEASE_MS`: it asks on every frame it draws, so
    /// a background tab or a hidden or covered window stops costing requests by itself.
    pub fn set_sidebar_demand(&self, owner: u64, instruments: Vec<InstrumentId>, visible: bool) {
        lock(&self.inner.engine).update_leased(owner, instruments, visible, now_ms());
    }

    pub(crate) fn renew_sidebar(&self, owner: u64) {
        lock(&self.inner.engine).renew_sidebar(owner, now_ms());
    }

    /// Keep the rest of this list in the book without subscribing to it: `ranked` are read in
    /// turns for a sort by a live column, `kept` only hold on to their last price.
    pub fn set_sidebar_pages(
        &self,
        owner: u64,
        visible: &[InstrumentId],
        ranked: &[InstrumentId],
        kept: &[InstrumentId],
    ) {
        let pages = engine::OtherPages::new(ranked, kept);
        lock(&self.inner.engine).update_pages(owner, visible.to_vec(), pages, now_ms());
    }

    /// The footer is redrawn by the existing workspace clock. It never
    /// schedules frames on behalf of a price change or to renew its lease.
    pub(crate) fn set_status_demand(&self, owner: u64, instruments: Vec<InstrumentId>) {
        lock(&self.inner.engine).update_status(owner, instruments, now_ms());
    }

    /// The market `owner`'s sidebar has selected: the only row of a source on the shared trade
    /// socket (Alpaca's) that is streamed for the watchlist, and `None` for no selection. Charts
    /// ask the same socket for their own markets.
    pub fn set_sidebar_focus(&self, owner: u64, focus: Option<InstrumentId>) {
        lock(&self.inner.engine).set_focus(owner, focus, now_ms());
    }

    /// The markets whose price in the book is from before anybody asked for them again, by
    /// instrument key: see [`Engine::unconfirmed`].
    pub fn unconfirmed(&self) -> std::collections::HashSet<String> {
        lock(&self.inner.engine).unconfirmed()
    }

    /// Drops a window's demand when it closes.
    pub fn release(&self, owner: u64) {
        lock(&self.inner.engine).release(owner, now_ms());
    }

    #[cfg(test)]
    pub(crate) fn expire_hidden_views(&self) {
        lock(&self.inner.engine).expire_leases(now_ms() + SIDEBAR_LEASE_MS + 1);
    }

    #[cfg(test)]
    pub(crate) fn subscriber_count(&self, instrument: &InstrumentId) -> usize {
        lock(&self.inner.engine).subscriber_count(instrument)
    }

    #[cfg(test)]
    pub fn has_subscriptions(&self) -> bool {
        lock(&self.inner.engine).has_subscriptions()
    }

    pub fn provider_health(&self) -> Vec<AlertProviderHealth> {
        lock(&self.inner.engine).provider_health()
    }
}

impl Drop for CoordinatorInner {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
    }
}

/// Socket trades wake the coordinator between UI batches only while
/// alerts need them. Routing still goes through the ordinary quote checks.
struct Incoming(mpsc::Sender<StreamTick>, Notify);

impl quote_stream::Listener for Incoming {
    fn tick(&self, tick: StreamTick) -> bool {
        if self.0.send(tick).is_err() {
            return false;
        }
        self.1.notify();
        true
    }
}

fn run(
    engine: &Arc<Mutex<Engine>>,
    book: &WatchlistQuoteBook,
    provider: &Arc<dyn QuoteProvider>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
    shutdown: &AtomicBool,
) {
    let (sender, receiver): (_, Receiver<StreamTick>) = mpsc::channel();
    let wake = {
        let thread = std::thread::current();
        let book = book.clone();
        Notify::new(move || {
            if book.alerts().active() {
                thread.unpark();
            }
        })
    };
    let listener = Arc::new(Incoming(sender, wake.clone()));
    let mut sockets: HashMap<DataSource, QuoteSocket> = HashMap::new();
    // The rows on the shared trade sockets (`QuoteStream::named_only`): the one connection of such a
    // source belongs to the trade hub, which also carries the open charts' markets.
    let mut rows: HashMap<DataSource, TradeFeed> = HashMap::new();
    let streamed: Vec<(DataSource, &dyn QuoteStream)> = venues()
        .filter_map(|venue| Some((venue.info().id, venue.quote_stream()?)))
        .collect();
    let mut last_round = i64::MIN / 2;
    // A key saved, replaced or removed opens, reopens or closes the socket that signs in with it
    // without a restart, so each socket's login stamp is read every tick (an atomic).
    let mut logins = LoginWatch::new(&streamed);
    let mut seen_revision = book.repaint_revision();

    while !shutdown.load(Ordering::Acquire) {
        let rows_streamed = rows.values().any(TradeFeed::wants_any);
        let interval = if rows_streamed { FOCUSED_TICK } else { TICK };
        let start = std::time::Instant::now();
        while let Some(left) = interval.checked_sub(start.elapsed()) {
            std::thread::park_timeout(left);
            if start.elapsed() >= interval {
                break;
            }
            // Keep the heavier demand rebuilds, polls and repaints batched.
            let mut ticks: Vec<_> = receiver.try_iter().collect();
            ticks.extend(rows.values().flat_map(TradeFeed::drain));
            if !ticks.is_empty() {
                lock(engine).receive_ticks(ticks, now_ms());
            }
        }
        let now = now_ms();
        let changed = logins.changed(&streamed);
        if !changed.is_empty() {
            lock(engine).refresh_supplies(provider.as_ref(), now);
            // A replaced key is used by a new connection; removing the open one makes the next
            // pass open it with the keys now saved. The trade hub reads the same stamp itself.
            for source in changed {
                sockets.remove(&source);
            }
        }
        let (streams, interval, active, renew) = {
            let mut guard = lock(engine);
            guard.expire_leases(now);
            guard.set_daily_change(crate::model::watchlist::daily_change::active(), now);
            (
                streamed
                    .iter()
                    .map(|&(source, stream)| (source, stream, guard.stream_products(source)))
                    .collect::<Vec<_>>(),
                guard.poll_interval_ms(),
                guard.has_subscriptions(),
                guard.lease_aging(now),
            )
        };
        if renew {
            // A sidebar that is on screen answers by drawing; one that is not lapses.
            repaint();
        }

        // One socket per streamed source, for every product any visible sidebar shows of it.
        for (source, stream, products) in streams {
            if stream.named_only() {
                let row = |symbol| (Want::Row, symbol);
                if let Some(feed) = rows.get(&source) {
                    feed.want(products.into_iter().map(row).collect());
                } else if !products.is_empty()
                    && let Some(feed) = trades::feed(source, wake.clone())
                {
                    feed.want(products.into_iter().map(row).collect());
                    rows.insert(source, feed);
                }
                continue;
            }
            if let Some(socket) = sockets.get_mut(&source)
                && !products.is_empty()
                && (socket.products() == products || socket.retarget(stream, &products))
            {
                continue;
            }
            sockets.remove(&source);
            if !products.is_empty() {
                sockets.insert(
                    source,
                    QuoteSocket::listened(stream, products, listener.clone()),
                );
            }
        }

        let mut ticks: Vec<StreamTick> = receiver.try_iter().collect();
        ticks.extend(rows.values().flat_map(TradeFeed::drain));
        if !ticks.is_empty() {
            lock(engine).receive_ticks(ticks, now);
        }

        if active && !(0..interval).contains(&now.saturating_sub(last_round)) {
            last_round = now;
            let missing = lock(engine).claim_chains(now);
            for instrument in missing {
                let (engine, provider) = (Arc::clone(engine), Arc::clone(provider));
                crate::service::work_queue::submit_for(instrument.source, move || {
                    engine::look_up_chain(&engine, provider.as_ref(), &instrument, now);
                });
            }
            // Dispatch each due listing asynchronously onto its own worker lane so a slow IBKR
            // batch never stalls WebSocket tick drains or Yahoo/Binance/Schwab quotes.
            let now = now_ms();
            let due = lock(engine).claim_quotes(now);
            for planned in due {
                let (engine, provider) = (Arc::clone(engine), Arc::clone(provider));
                crate::service::work_queue::submit_for(planned.listing.source, move || {
                    engine::fetch_claimed(&engine, provider.as_ref(), planned, &now_ms);
                });
            }
            let formulas = lock(engine).claim_formulas(now);
            for planned in formulas {
                let (engine, provider) = (Arc::clone(engine), Arc::clone(provider));
                let Some((_, first)) = planned.requests.first() else {
                    continue;
                };
                let symbol = first.symbol.as_str().to_owned();
                crate::service::work_queue::submit_for_market(
                    DataSource::Formula,
                    &symbol,
                    move || engine::fetch_claimed(&engine, provider.as_ref(), planned, &now_ms),
                );
            }
            // The previous closes of markets that lack one are read on each source's own lane, so a
            // slow candle endpoint never holds back the prices, the ticks or the repaints.
            let asked_at = now_ms();
            let references = lock(engine).claim_references(asked_at);
            for instrument in references {
                let (engine, provider) = (Arc::clone(engine), Arc::clone(provider));
                crate::service::work_queue::submit_for(instrument.source, move || {
                    engine::look_up_reference(&engine, provider.as_ref(), &instrument, asked_at);
                });
            }
        }

        let revision = book.repaint_revision();
        if revision != seen_revision {
            seen_revision = revision;
            repaint();
        }
    }
}
