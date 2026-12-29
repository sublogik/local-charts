//! What a frame of the portfolio cards costs, over ledgers of several sizes: ignored, run by name
//! (`docs/portfolio-cards.md`). The made-up ledger and the counters here serve the Portfolio tab's
//! own benchmark too (`ui::portfolio::tab::bench`). No network: every price, exchange rate and
//! candle is made up, and the daily history is complete, so no rebuild starts.

use super::PortfolioHost;
use super::card::PortfolioCardEnv;
use crate::clock::now_ms;
use crate::model::portfolio::card::{AssetMove, CardKind, PortfolioCard};
use crate::model::portfolio::history::{DAY_MS, start_of_day};
use crate::model::portfolio::statistics::PortfolioHistoryRange;
use crate::model::portfolio::{
    Portfolio, PortfolioAsset, PortfolioCurrency, PortfolioLedgerSnapshot, PortfolioSnapshot,
    PortfolioTransaction, PortfolioTransactionType,
};
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service::fx::Conversion;
use crate::service::portfolio::performers::PerformerFeed;
use crate::service::portfolio::quotes::{PortfolioFxRates, PortfolioQuoteFeed, instrument_for};
use crate::service::system::timezone::local_utc_offset_secs;
use crate::service::watchlist_quotes::{
    QuoteProvider, Supply, WatchlistQuoteBook, WatchlistQuoteCoordinator,
};
use crate::store::Store;
use eframe::egui;
use local_charts_market_core::{DataSource, Listing};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const SIZES: [usize; 4] = [0, 100, 1_000, 10_000];
const ASSETS: usize = 20;
const DAYS: i64 = 1_000;

// MARK: Counters

/// CPU cycles this thread has used; other work on the machine does not add to them.
#[cfg(windows)]
fn cycles() -> u64 {
    use std::ffi::{c_int, c_void};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> c_int;
    }
    let mut cycles = 0;
    // SAFETY: the pseudo handle of this thread and a place to write to.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

#[cfg(not(windows))]
fn cycles() -> u64 {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed().as_nanos() as u64
}

/// Allocations of this thread and their bytes, with `--features alloc-count`; zeros without.
#[cfg(feature = "alloc-count")]
mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static MADE: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    }

    struct Counting;

    fn note(size: usize) {
        let _ = MADE.try_with(|made| {
            let (count, bytes) = made.get();
            made.set((count + 1, bytes + size as u64));
        });
    }

    // SAFETY: every method forwards to `System` unchanged and only counts.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note(layout.size());
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            note(layout.size());
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            unsafe { System.dealloc(pointer, layout) }
        }
        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            note(size);
            unsafe { System.realloc(pointer, layout, size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    pub(super) fn made() -> (u64, u64) {
        MADE.get()
    }
}

#[cfg(not(feature = "alloc-count"))]
mod counting {
    pub(super) fn made() -> (u64, u64) {
        (0, 0)
    }
}

/// The CPU time and allocations of many runs of one piece of work.
pub(crate) struct Meter {
    per_ms: f64,
    times: Vec<f64>,
    made: (u64, u64),
}

impl Meter {
    /// Learns how many cycles a millisecond has: the most a busy thread gets in one, over several
    /// tries, since one that is interrupted gets fewer.
    pub(crate) fn new() -> Self {
        let per_ms = (0..20)
            .map(|_| {
                let (from, start) = (cycles(), Instant::now());
                while start.elapsed().as_micros() < 5_000 {
                    std::hint::spin_loop();
                }
                (cycles() - from) as f64 / (start.elapsed().as_secs_f64() * 1e3)
            })
            .fold(0.0, f64::max);
        Self {
            per_ms,
            times: Vec::new(),
            made: (0, 0),
        }
    }

    pub(crate) fn run<R>(&mut self, work: impl FnOnce() -> R) {
        let (from, made) = (cycles(), counting::made());
        std::hint::black_box(work());
        let (to, now) = (cycles(), counting::made());
        self.times.push((to - from) as f64 / self.per_ms);
        self.made.0 += now.0 - made.0;
        self.made.1 += now.1 - made.1;
    }

    /// Runs `work` over and over for `budget`, but at least 5 times.
    pub(crate) fn repeat<R>(&mut self, budget: Duration, mut work: impl FnMut() -> R) {
        let start = Instant::now();
        while self.times.len() < 5 || start.elapsed() < budget {
            self.run(&mut work);
        }
    }

    /// Prints the mean, median and most of the runs, and starts over.
    pub(crate) fn report(&mut self, label: &str) {
        let mut times = std::mem::take(&mut self.times);
        times.sort_by(f64::total_cmp);
        let runs = times.len();
        let (count, bytes) = std::mem::take(&mut self.made);
        println!(
            "{label:<52} mean {:>8.4} ms  median {:>8.4}  most {:>8.4}  allocations {:>8.1}  {:>9.1} KB  n={runs}",
            times.iter().sum::<f64>() / runs as f64,
            times[runs / 2],
            times[runs - 1],
            count as f64 / runs as f64,
            bytes as f64 / 1024.0 / runs as f64,
        );
    }
}

// MARK: A made-up ledger

pub(crate) struct Silent;

impl QuoteProvider for Silent {
    fn supply(&self, _: Listing) -> Supply {
        Supply::Polled
    }
    fn quotes(
        &self,
        _: Listing,
        _: &[local_charts_market::venue::quotes::QuoteRequest],
    ) -> Result<
        local_charts_market::venue::quotes::Outcome,
        local_charts_market::error::ProviderError,
    > {
        Ok(Default::default())
    }
    fn batch_size(&self, _: Listing) -> usize {
        usize::MAX
    }
    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

/// A euro is worth a little more every day.
struct Rates;

impl Rates {
    fn at(ms: i64) -> Conversion {
        Conversion {
            rate: 1.0 + ms.div_euclid(DAY_MS) as f64 * 1e-6,
            observation_ms: ms,
            is_cached: false,
        }
    }
}

impl PortfolioFxRates for Rates {
    fn conversion(
        &self,
        _: PortfolioCurrency,
        _: PortfolioCurrency,
        on: Option<i64>,
    ) -> Result<Conversion, String> {
        Ok(Self::at(on.unwrap_or_else(now_ms)))
    }
    fn conversions(
        &self,
        _: PortfolioCurrency,
        _: PortfolioCurrency,
        dates: &[i64],
    ) -> HashMap<i64, Result<Conversion, String>> {
        dates.iter().map(|ms| (*ms, Ok(Self::at(*ms)))).collect()
    }
}

/// An asset priced in euros, so nothing asks a provider for its intraday candles, from a source
/// whose logos are never looked up.
fn asset(index: usize) -> PortfolioAsset {
    PortfolioAsset {
        key: format!("CoinMarketCap:C{index}"),
        symbol: format!("C{index}"),
        name: format!("Company {index}"),
        source: DataSource::CoinMarketCap,
        quote_currency: PortfolioCurrency::Eur,
        metadata: HashMap::new(),
    }
}

/// `count` trades of twenty assets spread over a thousand days, two buys to a sale, with a
/// complete daily history.
fn ledger(count: usize, now: i64) -> PortfolioLedgerSnapshot {
    let first = now - (DAYS - 1) * DAY_MS;
    let step = (now - first) / count.max(1) as i64;
    let transactions = (0..count).map(|index| {
        let round = index / ASSETS;
        let at = first + index as i64 * step;
        PortfolioTransaction {
            id: index as u64 + 10,
            portfolio_id: 1,
            asset: asset(index % ASSETS),
            kind: if round % 3 == 2 {
                PortfolioTransactionType::Sell
            } else {
                PortfolioTransactionType::Buy
            },
            quantity: 1.0 + (index % 7) as f64 * 0.1,
            price: Some(100.0 + (index % 97) as f64),
            price_currency: PortfolioCurrency::Eur,
            fee: 0.35,
            fee_currency: PortfolioCurrency::Eur,
            timestamp: at,
            notes: format!("order {index}"),
            source: Default::default(),
            external_transaction_id: None,
            created_at: at,
            updated_at: at,
        }
    });
    PortfolioLedgerSnapshot {
        portfolios: vec![Portfolio::new(1, "Main", first)],
        transactions: transactions.collect(),
        historical_snapshots: (0..DAYS)
            .filter(|_| count > 0)
            .map(|day| PortfolioSnapshot {
                portfolio_id: 1,
                timestamp: start_of_day(first + day * DAY_MS, local_utc_offset_secs),
                value: 1_000.0 + day as f64,
                net_contributions: 900.0,
                realized_pnl: 0.0,
                unrealized_pnl: 100.0 + day as f64,
                is_complete: true,
            })
            .collect(),
        selected_portfolio_id: Some(1),
        ..Default::default()
    }
}

/// A host over a ledger of `count` transactions, and the prices behind it.
pub(crate) struct Fixture {
    pub(crate) host: Arc<Mutex<PortfolioHost>>,
    pub(crate) quotes: PortfolioQuoteFeed,
    book: WatchlistQuoteBook,
    price: f64,
}

impl Fixture {
    pub(crate) fn new(count: usize) -> Self {
        let store = Store::open_in_memory().expect("open store");
        store
            .save_portfolio_ledger(&ledger(count, now_ms()))
            .expect("save the ledger");
        let host = PortfolioHost::load(Arc::new(Mutex::new(store)));
        assert_eq!(host.snapshot().transactions.len(), count);
        let book = WatchlistQuoteBook::default();
        // It writes to a book of its own: it finds no price, and would take these away.
        let coordinator = WatchlistQuoteCoordinator::with_provider(
            WatchlistQuoteBook::default(),
            Arc::new(|| {}),
            Arc::new(Silent),
            Default::default(),
        );
        let mut fixture = Self {
            host: Arc::new(Mutex::new(host)),
            quotes: PortfolioQuoteFeed::new(
                book.clone(),
                coordinator,
                Arc::new(Rates),
                Arc::new(|| {}),
            ),
            book,
            price: 100.0,
        };
        fixture.tick(ASSETS);
        fixture
    }

    /// New prices for the first `assets` assets.
    pub(crate) fn tick(&mut self, assets: usize) {
        self.price += 0.01;
        let quotes = (0..assets).map(|index| {
            let quote = WatchlistQuote {
                last: Some(self.price + index as f64),
                change: Some(1.0),
                timestamp_ms: Some(now_ms()),
                freshness: Freshness::Live,
                ..Default::default()
            };
            (instrument_for(&asset(index)).key(), quote)
        });
        self.book.apply(quotes.collect());
    }
}

/// How prices move while frames are drawn.
#[derive(Clone, Copy)]
pub(crate) enum Market {
    /// One price changes a second.
    OneASecond,
    /// Every price changes before every frame.
    EveryFrame,
}

impl Market {
    pub(crate) const ALL: [(Self, &'static str); 2] = [
        (Self::OneASecond, "one price a second"),
        (Self::EveryFrame, "every price each frame"),
    ];

    /// Draws for `length` at 60 frames a second with prices moving so.
    pub(crate) fn play(
        self,
        fixture: &mut Fixture,
        length: Duration,
        mut frame: impl FnMut(&Fixture),
    ) {
        const FRAME: Duration = Duration::from_micros(16_667);
        let (start, mut ticked) = (Instant::now(), Instant::now());
        while start.elapsed() < length {
            let began = Instant::now();
            match self {
                Self::EveryFrame => fixture.tick(ASSETS),
                Self::OneASecond if ticked.elapsed() >= Duration::from_secs(1) => {
                    ticked = Instant::now();
                    fixture.tick(1);
                }
                Self::OneASecond => {}
            }
            frame(fixture);
            std::thread::sleep(FRAME.saturating_sub(began.elapsed()));
        }
    }
}

#[test]
#[ignore = "measures what a frame of the portfolio cards costs"]
fn portfolio_card_frame_cost() {
    let mut meter = Meter::new();
    let cards = [
        (CardKind::Allocation, PortfolioHistoryRange::OneMonth),
        (CardKind::Value, PortfolioHistoryRange::OneMonth),
        (CardKind::ValueChart, PortfolioHistoryRange::OneYear),
        (CardKind::ValueChart, PortfolioHistoryRange::OneDay),
        (CardKind::TopPerformers, PortfolioHistoryRange::OneMonth),
    ]
    .map(|(kind, range)| PortfolioCard {
        range,
        ..PortfolioCard::new(kind, None)
    });
    for size in SIZES {
        let mut fixture = Fixture::new(size);
        let performers = PerformerFeed::with_fetcher(Arc::new(|_, _, _| {
            Some(AssetMove {
                start: 1.0,
                latest: 2.0,
            })
        }));
        let env = PortfolioCardEnv::with_performers(
            Arc::clone(&fixture.host),
            fixture.quotes.clone(),
            performers,
        );
        let ctx = egui::Context::default();
        let mut runtimes = cards.map(|_| env.runtime());
        // The first valuations, and the first candles.
        for _ in 0..40 {
            for (runtime, card) in runtimes.iter_mut().zip(&cards) {
                env.view(runtime, card, &ctx);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        for (runtime, card) in runtimes.iter_mut().zip(&cards) {
            let view = env.view(runtime, card, &ctx);
            assert!(!view.loading && view.error.is_none() && !view.loading_performance);
            meter.repeat(Duration::from_millis(400), || env.view(runtime, card, &ctx));
            meter.report(&format!(
                "{size:>6} | {} {} | quiet",
                card.kind.title(),
                card.range.title()
            ));
        }
        for (market, name) in Market::ALL {
            market.play(&mut fixture, Duration::from_millis(4_500), |_| {
                meter.run(|| {
                    for (runtime, card) in runtimes.iter_mut().zip(&cards) {
                        std::hint::black_box(env.view(runtime, card, &ctx));
                    }
                });
            });
            meter.report(&format!("{size:>6} | the five cards | {name}"));
        }
    }
}
