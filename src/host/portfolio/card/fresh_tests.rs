//! What a card shows is what a computation from nothing shows, whatever changed before it.
//!
//! [`Fresh`] is the reference: the straight computation, with nothing kept but the last projection,
//! from the ledger, the settings, the prices, the exchange rates and the clock. Every step of the
//! random walk changes one of them (or none) and compares each card, to the last bit of every
//! figure. No network: the assets are of a source that lists none of them, so a rebuild of the
//! history ends at once.

use super::*;
use crate::host::portfolio::PortfolioLedger;
use crate::i18n::{Locale, with_locale};
use crate::model::portfolio::accounting::{ClosedPosition, holdings_and_closed, net_contributions};
use crate::model::portfolio::card::AssetMove;
use crate::model::portfolio::history::{
    DAY_MS, INTRADAY_STEP_MS, intraday_snapshots, intraday_uses_only_currency, sum_intraday,
};
use crate::model::portfolio::statistics::PortfolioStatistics;
use crate::model::portfolio::{
    PortfolioAsset, PortfolioCurrency, PortfolioError, PortfolioHolding, PortfolioSnapshot,
    PortfolioTransaction, PortfolioTransactionType,
};
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service::fx::Conversion;
use crate::service::portfolio::quotes::{
    PortfolioFxRates, PortfolioProjection, build_projection, instrument_for,
};
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::service::work_queue::wait_until;
use crate::store::{SharedStore, Store};
use local_charts_market_core::DataSource;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::AtomicBool;

const NOW: i64 = 1_750_000_000_000;

/// SplitMix64: the same walk every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }
    fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
    fn between(&mut self, from: f64, to: f64) -> f64 {
        from + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (to - from)
    }
    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

/// Rates that differ by pair and by day, and that can be out of reach for a day in the past.
#[derive(Default)]
struct Rates {
    down: AtomicBool,
}

impl Rates {
    fn rate(from: PortfolioCurrency, to: PortfolioCurrency, ms: i64) -> f64 {
        let worth =
            |currency: PortfolioCurrency| 1.0 + currency.code().as_bytes()[0] as f64 / 311.0;
        worth(from) / worth(to) * (1.0 + ms.div_euclid(DAY_MS).rem_euclid(97) as f64 / 1_013.0)
    }
}

impl PortfolioFxRates for Rates {
    fn conversion(
        &self,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        on: Option<i64>,
    ) -> Result<Conversion, String> {
        Ok(Conversion {
            rate: Self::rate(from, to, on.unwrap_or(0)),
            observation_ms: on.unwrap_or(0),
            is_cached: false,
        })
    }
    fn conversions(
        &self,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        dates: &[i64],
    ) -> HashMap<i64, Result<Conversion, String>> {
        let answer = |ms: i64| {
            if self.down.load(Ordering::SeqCst) {
                Err("no rate".to_owned())
            } else {
                self.conversion(from, to, Some(ms))
            }
        };
        dates.iter().map(|ms| (*ms, answer(*ms))).collect()
    }
}

/// How a market moved since `since_ms`: it depends on the day alone, as the feed keeps an answer
/// for at least the part of a day it was asked for in.
fn moved(asset: &PortfolioAsset, since_ms: i64) -> AssetMove {
    AssetMove {
        start: 1.0 + since_ms.div_euclid(DAY_MS).rem_euclid(41) as f64 + asset.key.len() as f64,
        latest: 20.0
            + asset
                .key
                .as_bytes()
                .last()
                .map_or(0.0, |b| f64::from(*b) / 7.0),
    }
}

fn asset(index: usize) -> PortfolioAsset {
    use PortfolioCurrency::{Eur, Gbp};
    PortfolioAsset {
        key: format!("CoinMarketCap:C{index}"),
        symbol: format!("C{index}"),
        name: format!("Company {index}"),
        source: DataSource::CoinMarketCap,
        // Never dollars: the 1D replay would ask for their candles.
        quote_currency: [Eur, Gbp][index % 2],
        metadata: HashMap::new(),
    }
}

const ASSETS: usize = 7;

fn trade(dice: &mut Dice, id: u64, portfolio_id: u64, now: i64) -> PortfolioTransaction {
    use PortfolioTransactionType::*;
    let asset = asset(dice.below(ASSETS));
    let currency = dice.pick(&[asset.quote_currency, PortfolioCurrency::Usd]);
    let timestamp = now - (dice.below(500 * 24) as i64) * 3_600_000 - 1;
    PortfolioTransaction {
        id,
        portfolio_id,
        asset,
        kind: dice.pick(&[Buy, Buy, Buy, Buy, TransferIn, Reward, Sell, Fee]),
        quantity: dice.between(0.1, 9.0),
        price: (!dice.chance(6)).then(|| dice.between(0.5, 900.0)),
        price_currency: currency,
        fee: if dice.chance(2) {
            dice.between(0.0, 3.0)
        } else {
            0.0
        },
        fee_currency: currency,
        timestamp,
        notes: String::new(),
        source: Default::default(),
        external_transaction_id: None,
        created_at: timestamp,
        updated_at: timestamp,
    }
}

fn point(dice: &mut Dice, portfolio_id: u64, timestamp: i64) -> PortfolioSnapshot {
    PortfolioSnapshot {
        portfolio_id,
        timestamp,
        value: dice.between(0.0, 9_000.0),
        net_contributions: dice.between(0.0, 5_000.0),
        realized_pnl: dice.between(-50.0, 50.0),
        unrealized_pnl: dice.between(-500.0, 500.0),
        is_complete: true,
    }
}

/// The straight computation of a card. It keeps what the quote feed keeps between frames: the
/// last projection of the ledger, scope and currency on screen.
#[derive(Default)]
struct Fresh {
    basis: Option<(PortfolioLedgerSnapshot, HashSet<u64>, PortfolioCurrency)>,
    projection: Option<PortfolioProjection>,
    error: Option<String>,
    closed: Vec<ClosedPosition>,
    net_contributions: f64,
}

/// Everything outside the ledger that a view reads.
struct World<'a> {
    host: &'a PortfolioHost,
    book: &'a WatchlistQuoteBook,
    fx: &'a Rates,
    now: i64,
}

impl Fresh {
    /// `card` now. `valued` says when the feed last valued the portfolio, if it did since the
    /// card was last compared.
    fn view(&mut self, world: &World, card: &PortfolioCard, valued: Option<i64>) -> CardData {
        let World { host, now, .. } = *world;
        let snapshot = host.snapshot().clone();
        let selected = card
            .portfolio_id
            .filter(|id| snapshot.portfolios.iter().any(|p| p.id == *id));
        let scope = scope_of(&snapshot, selected);
        if scope.is_empty() {
            return CardData {
                has_portfolios: false,
                error: None,
                ..unavailable(card, now, local_offset())
            };
        }
        let currency = host.reporting_currency_for(selected);
        let basis = Some((snapshot.clone(), scope.clone(), currency));
        if self.basis != basis {
            assert!(
                valued.is_some(),
                "another ledger, scope or currency is valued again"
            );
            self.basis = basis;
            self.projection = None;
        }
        if let Some(at) = valued {
            self.error = None;
            match build_projection(&snapshot, &scope, currency, world.book, world.fx, at) {
                Ok(new) if new.awaiting_asset_count > 0 && self.projection.is_none() => {}
                Ok(new) => self.projection = Some(new),
                Err(error) => self.error = Some(error),
            }
        }

        let projected = self.projection.as_ref();
        let transactions: Vec<PortfolioTransaction> = projected.map_or_else(
            || {
                snapshot
                    .transactions
                    .iter()
                    .filter(|transaction| scope.contains(&transaction.portfolio_id))
                    .cloned()
                    .collect()
            },
            |projection| projection.transactions.to_vec(),
        );
        let quotes = projected.map_or_else(HashMap::new, |projection| projection.quotes.clone());
        let (held, closed, ledger_error) =
            match holdings_and_closed(&transactions, &scope, None, &quotes, now) {
                Ok((held, closed)) => (held, closed, None),
                Err(error) => (Vec::new(), Vec::new(), Some(error.message())),
            };
        self.closed = closed;
        let total_value: f64 = held
            .iter()
            .filter_map(|holding| holding.current_value)
            .sum();
        let contributions = net_contributions(&transactions, &scope, None);
        self.net_contributions = contributions;
        let daily = projected.map_or_else(Vec::new, |projection| projection.history.clone());
        let history = match card.kind {
            CardKind::ValueChart => {
                let intraday = if card.range == PortfolioHistoryRange::OneDay && projected.is_some()
                {
                    intraday(&snapshot, &scope, &transactions, currency, world.fx, now)
                } else {
                    Vec::new()
                };
                if intraday.is_empty() {
                    card.range.filter(&daily, now)
                } else {
                    intraday
                }
            }
            CardKind::Value => PortfolioHistoryRange::OneMonth.filter(&daily, now),
            CardKind::Allocation | CardKind::TopPerformers => Vec::new(),
        };
        let day_change = (card.kind == CardKind::Value)
            .then(|| PortfolioStatistics::new(&held, &daily, &transactions).day_change)
            .flatten();
        let period_change = (card.kind == CardKind::ValueChart)
            .then(|| PortfolioPeriodChange::new(&history, total_value, contributions))
            .flatten();
        let ranking = if card.kind == CardKind::TopPerformers {
            performance(&held, &moves(&held, &transactions, card.range, now))
        } else {
            Performance::default()
        };
        CardData {
            has_portfolios: true,
            scope_name: card.scope_name(&snapshot.portfolios),
            unpriced: projected.map_or(0, |projection| projection.unpriced_asset_count),
            holdings: Arc::new(held),
            history: Arc::new(history),
            total_value,
            day_change,
            period_change,
            formatter: PortfolioValueFormatter::new(currency, host.privacy_mode()),
            loading: projected.is_none(),
            loading_history: false,
            error: self.error.clone().or(ledger_error),
            performance: ranking,
            loading_performance: false,
            now_ms: now,
            utc_offset_secs: local_offset(),
        }
    }
}

fn intraday(
    snapshot: &PortfolioLedgerSnapshot,
    scope: &HashSet<u64>,
    transactions: &[PortfolioTransaction],
    currency: PortfolioCurrency,
    fx: &Rates,
    now: i64,
) -> Vec<PortfolioSnapshot> {
    let covered: Vec<&Portfolio> = snapshot
        .portfolios
        .iter()
        .filter(|portfolio| scope.contains(&portfolio.id))
        .collect();
    if covered.iter().any(|portfolio| {
        portfolio.base_currency != PortfolioCurrency::Usd
            || !intraday_uses_only_currency(transactions, portfolio.id, PortfolioCurrency::Usd, now)
    }) {
        return Vec::new();
    }
    let rate = if currency == PortfolioCurrency::Usd {
        1.0
    } else {
        fx.conversion(PortfolioCurrency::Usd, currency, None)
            .expect("today's rate")
            .rate
    };
    let series: Vec<Vec<PortfolioSnapshot>> = covered
        .iter()
        .map(|portfolio| intraday_snapshots(transactions, portfolio.id, &HashMap::new(), rate, now))
        .collect();
    match series.len() {
        1 => series.into_iter().next().unwrap_or_default(),
        _ => sum_intraday(&series),
    }
}

fn moves(
    held: &[PortfolioHolding],
    transactions: &[PortfolioTransaction],
    range: PortfolioHistoryRange,
    now: i64,
) -> HashMap<String, AssetMove> {
    held.iter()
        .filter(|holding| holding.quantity > 0.0)
        .filter_map(|holding| {
            let first = transactions
                .iter()
                .filter(|tx| tx.kind.adds_quantity() && tx.asset.key == holding.asset.key)
                .map(|tx| tx.timestamp)
                .min();
            let start = range.duration_ms().map(|duration| now - duration);
            let since = start.into_iter().chain(first).max()?;
            Some((holding.asset.key.clone(), moved(&holding.asset, since)))
        })
        .collect()
}

struct Shown {
    card: PortfolioCard,
    runtime: CardRuntime,
    fresh: Fresh,
    generation: u64,
}

/// A market whose price went away, until the next change.
type Missing = Option<usize>;

struct Rig {
    store: SharedStore,
    env: PortfolioCardEnv,
    book: WatchlistQuoteBook,
    fx: Arc<Rates>,
    ctx: egui::Context,
    now: i64,
    cards: Vec<Shown>,
    missing: Missing,
    /// Of every view compared, so that two versions of the app can be compared too.
    digest: DefaultHasher,
}

impl Rig {
    fn new(ledger: &PortfolioLedgerSnapshot) -> Self {
        let store = Store::open_in_memory().expect("open store");
        store.save_portfolio_ledger(ledger).expect("save");
        let store: SharedStore = Arc::new(Mutex::new(store));
        let book = WatchlistQuoteBook::default();
        let fx = Arc::new(Rates::default());
        // It writes to a book of its own: only the test changes a price.
        let coordinator = WatchlistQuoteCoordinator::with_provider(
            WatchlistQuoteBook::default(),
            Arc::new(|| {}),
            Arc::new(crate::host::portfolio::bench::Silent),
            Default::default(),
        );
        let quotes = PortfolioQuoteFeed::new(
            book.clone(),
            coordinator,
            Arc::clone(&fx) as Arc<dyn PortfolioFxRates>,
            Arc::new(|| {}),
        );
        let performers = PerformerFeed::with_fetcher(Arc::new(|asset, since_ms, _| {
            Some(moved(asset, since_ms))
        }));
        let host = Arc::new(Mutex::new(PortfolioHost::load(Arc::clone(&store))));
        Self {
            store,
            env: PortfolioCardEnv::with_performers(host, quotes, performers),
            book,
            fx,
            ctx: egui::Context::default(),
            now: NOW,
            cards: Vec::new(),
            missing: None,
            digest: DefaultHasher::new(),
        }
    }

    fn host(&self) -> std::sync::MutexGuard<'_, PortfolioHost> {
        self.env.host.lock().expect("the host")
    }

    fn show(&mut self, kind: CardKind, portfolio_id: Option<u64>, range: PortfolioHistoryRange) {
        self.cards.push(Shown {
            card: PortfolioCard {
                range,
                ..PortfolioCard::new(kind, portfolio_id)
            },
            runtime: self.env.runtime(),
            fresh: Fresh::default(),
            generation: 0,
        });
    }

    fn quote(&self, index: usize, last: Option<f64>, change: Option<f64>, freshness: Freshness) {
        self.book.apply(HashMap::from([(
            instrument_for(&asset(index)).key(),
            WatchlistQuote {
                last,
                change,
                timestamp_ms: Some(self.now - 200_000),
                freshness,
                ..Default::default()
            },
        )]));
    }

    /// Compares every card with the straight computation, once nothing is at work for it.
    fn compare(&mut self, after: &str) {
        for index in 0..self.cards.len() {
            let mut seen = String::new();
            // A view that starts some work may be over after it: the card has settled when a view
            // with nothing at work before it shows what the one before showed.
            wait_until("the card never settled", || {
                let revision = self.host().revision();
                let shown = &mut self.cards[index];
                let idle = !shown.runtime.feed.is_working() && !shown.runtime.intraday.is_working();
                shown.runtime.feed.refresh_now();
                let generation = shown.runtime.feed.generation();
                let data = self
                    .env
                    .view_at(&mut shown.runtime, &shown.card, &self.ctx, self.now);
                let loading = data.loading_history
                    || data.loading_performance
                    || generation != shown.runtime.feed.generation();
                // `Debug` writes every bit of a figure, the sign of a zero included.
                let before = std::mem::replace(&mut seen, format!("{data:#?}"));
                // A rebuild the view stored is another ledger from the next frame on.
                let same_ledger = revision == self.host().revision();
                idle && !loading && same_ledger && before == seen
            });
            let shown = &mut self.cards[index];
            let generation = shown.runtime.feed.generation();
            let valued = (generation != shown.generation).then_some(self.now);
            shown.generation = generation;
            let host = self.env.host.lock().expect("the host");
            let world = World {
                host: &host,
                book: &self.book,
                fx: &self.fx,
                now: self.now,
            };
            let expected = shown.fresh.view(&world, &shown.card, valued);
            let expected = format!("{expected:#?}");
            let differs = seen.lines().zip(expected.lines()).find(|(a, b)| a != b);
            assert!(
                seen == expected,
                "{:?} after {after}: shown and fresh differ: {differs:?}",
                shown.card
            );
            seen.hash(&mut self.digest);
            // What the Portfolio tab reads of a valuation besides.
            if let Some(kept) = shown.runtime.valuation.last() {
                assert_eq!(kept.closed(), shown.fresh.closed, "after {after}");
                assert_eq!(
                    kept.net_contributions().to_bits(),
                    shown.fresh.net_contributions.to_bits(),
                    "after {after}"
                );
            }
        }
    }
}

fn ledger(dice: &mut Dice) -> PortfolioLedgerSnapshot {
    let mut archived = Portfolio::new(3, "Old", 0);
    archived.is_archived = true;
    let mut second = Portfolio::new(2, "Euros", 0);
    second.base_currency = PortfolioCurrency::Eur;
    let mut snapshot = PortfolioLedgerSnapshot {
        portfolios: vec![Portfolio::new(1, "Main", 0), second, archived],
        selected_portfolio_id: Some(1),
        ..Default::default()
    };
    for id in 0..60 {
        let portfolio = dice.pick(&[1, 1, 2, 3]);
        snapshot
            .transactions
            .push(trade(dice, 100 + id, portfolio, NOW));
    }
    for day in 0..400 {
        for portfolio in [1, 2] {
            let at = NOW - day * DAY_MS;
            snapshot
                .historical_snapshots
                .push(point(dice, portfolio, at));
        }
    }
    snapshot
}

/// Drops the sales a ledger cannot cover, so most of the walk has holdings to compare.
fn covered(snapshot: &mut PortfolioLedgerSnapshot) {
    for portfolio in 1..=3 {
        let ids = HashSet::from([portfolio]);
        while holdings_and_closed(&snapshot.transactions, &ids, None, &HashMap::new(), 0).is_err() {
            let at = snapshot
                .transactions
                .iter()
                .position(|tx| tx.portfolio_id == portfolio && !tx.kind.adds_quantity())
                .expect("only a sale can fail");
            snapshot.transactions.remove(at);
        }
    }
}

#[test]
fn a_card_always_shows_what_a_computation_from_nothing_shows() {
    walk(1..=3, 40);
}

#[test]
#[ignore = "the same walk, much longer"]
fn a_card_always_shows_what_a_computation_from_nothing_shows_for_long() {
    walk(100..=120, 150);
}

fn walk(seeds: std::ops::RangeInclusive<u64>, steps: u64) {
    use CardKind::*;
    use PortfolioHistoryRange::*;
    for seed in seeds {
        let mut dice = Dice(seed);
        let mut start = ledger(&mut dice);
        covered(&mut start);
        let mut rig = Rig::new(&start);
        for index in 0..ASSETS {
            rig.quote(index, Some(50.0), Some(1.0), Freshness::Live);
        }
        for (kind, portfolio, range) in [
            (ValueChart, Some(1), OneDay),
            (ValueChart, None, OneMonth),
            (Value, Some(2), OneMonth),
            (Value, Some(99), OneMonth),
            (Allocation, None, OneMonth),
            (TopPerformers, Some(1), OneWeek),
        ] {
            rig.show(kind, portfolio, range);
        }
        rig.compare("the start");
        for step in 0..steps {
            let what = change(&mut rig, &mut dice, 1_000 + step);
            rig.compare(&format!("step {step} of seed {seed}: {what}"));
        }
        println!("seed {seed}: {:016x}", rig.digest.finish());
    }
}

/// One random change of one input.
fn change(rig: &mut Rig, dice: &mut Dice, new_id: u64) -> &'static str {
    use PortfolioCurrency::{Eur, Gbp, Usd};
    let now = rig.now;
    if let Some(index) = rig.missing.take() {
        // A valuation from nothing waits for it, but not for ever.
        rig.quote(index, Some(30.0), None, Freshness::Live);
    }
    match dice.below(20) {
        0..=2 => {
            let freshness = dice.pick(&[
                Freshness::Live,
                Freshness::Live,
                Freshness::Delayed,
                Freshness::PreviousClose,
                Freshness::MarketClosed,
                Freshness::Frozen,
                Freshness::Stale,
            ]);
            let change = (!dice.chance(4)).then(|| dice.between(-5.0, 5.0));
            rig.quote(
                dice.below(ASSETS),
                Some(dice.between(1.0, 400.0)),
                change,
                freshness,
            );
            "one price"
        }
        3 => {
            rig.quote(dice.below(ASSETS), None, None, Freshness::Unavailable);
            "a market without a price"
        }
        4..=5 => {
            // Up to and over the moments prices go stale, points leave a range and days turn.
            rig.now += dice.pick(&[
                1,
                99_999,
                100_000,
                100_001,
                300_000,
                300_001,
                INTRADAY_STEP_MS,
                DAY_MS - 1,
                DAY_MS,
                8 * DAY_MS,
            ]);
            "the clock moving on"
        }
        6 => {
            rig.now -= dice.pick(&[1, 300_001, DAY_MS]);
            "the clock being set back"
        }
        7 => {
            let id = dice.pick(&[None, Some(1), Some(2)]);
            let currency = dice.pick(&[Usd, Eur, Gbp]);
            rig.host().set_reporting_currency(id, currency);
            "another currency"
        }
        8 => {
            let on = !rig.host().privacy_mode();
            rig.host().set_privacy_mode(on);
            "the privacy switch"
        }
        9 => {
            let id = dice.pick(&[None, Some(1)]);
            let _ = rig.host().select(id);
            "another selection in the tab"
        }
        10 => {
            let shown = dice.below(rig.cards.len());
            rig.cards[shown].card.range = dice.pick(&PortfolioHistoryRange::ALL);
            "another range"
        }
        11 => {
            // As a sync or another program does it: behind the host's back, then a reload.
            let mut snapshot = rig.host().snapshot().clone();
            let portfolio = dice.pick(&[1, 2]);
            let row = trade(dice, new_id, portfolio, now);
            snapshot.transactions.push(row);
            if !dice.chance(5) {
                covered(&mut snapshot);
            }
            rig.store
                .lock()
                .expect("the store")
                .save_portfolio_ledger(&snapshot)
                .expect("save");
            rig.host().reload();
            "a ledger written by someone else"
        }
        12 => {
            let mut snapshot = rig.host().snapshot().clone();
            if snapshot.transactions.is_empty() {
                return "nothing";
            }
            let at = dice.below(snapshot.transactions.len());
            snapshot.transactions[at].quantity = dice.between(0.1, 20.0);
            snapshot.transactions[at].price = Some(dice.between(1.0, 50.0));
            covered(&mut snapshot);
            rig.host().replace_ledger(PortfolioLedger::new(snapshot));
            "an edited trade"
        }
        13 => {
            let mut snapshot = rig.host().snapshot().clone();
            let portfolio = dice.pick(&[1, 2]);
            let row = point(dice, portfolio, now - DAY_MS);
            snapshot.historical_snapshots.push(row);
            rig.host().replace_ledger(PortfolioLedger::new(snapshot));
            "a day of history"
        }
        14 => {
            let down = !rig.fx.down.load(Ordering::SeqCst);
            rig.fx.down.store(down, Ordering::SeqCst);
            // Rates are read when prices or the ledger are.
            rig.quote(0, Some(dice.between(1.0, 400.0)), None, Freshness::Live);
            "exchange rates coming and going"
        }
        15 => {
            let index = dice.below(ASSETS);
            let key = instrument_for(&asset(index)).key();
            rig.book.remove(&[key]);
            rig.missing = Some(index);
            "a market nobody asks about any more"
        }
        16 => {
            let mut snapshot = rig.host().snapshot().clone();
            for row in 0..=dice.below(9) as u64 {
                let portfolio = dice.pick(&[1, 2]);
                let row = trade(dice, 100_000 + new_id * 10 + row, portfolio, now);
                snapshot.transactions.push(row);
            }
            covered(&mut snapshot);
            // Not by the host's own import: it takes no trades of this source.
            rig.host().replace_ledger(PortfolioLedger::new(snapshot));
            "many trades at once"
        }
        17 => {
            let mut snapshot = rig.host().snapshot().clone();
            let mut row = trade(dice, 200_000 + new_id, 1, now);
            row.kind = PortfolioTransactionType::Buy;
            snapshot.transactions.push(row);
            rig.host().replace_ledger(PortfolioLedger::new(snapshot));
            "an added trade"
        }
        18 => {
            let snapshot = rig.host().snapshot().clone();
            let at = dice.below(snapshot.portfolios.len());
            let mut portfolio = snapshot.portfolios[at].clone();
            match dice.below(3) {
                0 => portfolio.is_archived = !portfolio.is_archived,
                1 => portfolio.base_currency = dice.pick(&[Usd, Eur, Gbp]),
                _ => portfolio.name.push('x'),
            }
            let _ = rig.host().update_portfolio(portfolio);
            "a portfolio's name, currency or archive mark"
        }
        _ => {
            if dice.chance(3) {
                let _ = rig.host().delete_portfolio(2);
                "a deleted portfolio"
            } else {
                let id = rig.host().snapshot().transactions.first().map(|tx| tx.id);
                if let Some(id) = id {
                    let _ = rig.host().delete_transaction(id);
                }
                "a deleted trade"
            }
        }
    }
}

#[test]
fn a_frame_with_no_news_shares_the_last_one_and_any_news_does_not() {
    let mut dice = Dice(9);
    let mut start = ledger(&mut dice);
    covered(&mut start);
    let mut rig = Rig::new(&start);
    for index in 0..ASSETS {
        rig.quote(index, Some(50.0), Some(1.0), Freshness::Live);
    }
    rig.show(CardKind::Value, Some(1), PortfolioHistoryRange::OneMonth);
    rig.compare("the start");
    // Past the moment a point of the made-up history leaves the range.
    let now = rig.now + 1_000;
    let view = |rig: &mut Rig, now| {
        let shown = &mut rig.cards[0];
        rig.env
            .view_at(&mut shown.runtime, &shown.card, &rig.ctx, now)
    };
    let first = view(&mut rig, now);
    let again = view(&mut rig, now + 16);
    assert!(Arc::ptr_eq(&first.holdings, &again.holdings));
    assert!(Arc::ptr_eq(&first.history, &again.history));
    assert_eq!(again.now_ms, now + 16, "the clock itself is never kept");
    // Prices are stale after five minutes, whether or not one arrives.
    let now = rig.now;
    let fresh = view(&mut rig, now + 300_000);
    assert!(fresh.holdings.iter().all(|holding| !holding.is_price_stale));
    let stale = view(&mut rig, now + 300_001);
    assert!(stale.holdings.iter().all(|holding| holding.is_price_stale));
}

/// A frame takes the ledger once. One published before the frame ends belongs to the next frame.
#[test]
fn a_ledger_published_during_a_frame_is_valued_in_the_next() {
    let mut dice = Dice(5);
    let mut start = ledger(&mut dice);
    covered(&mut start);
    let rig = Rig::new(&start);
    for index in 0..ASSETS {
        rig.quote(index, Some(50.0), Some(1.0), Freshness::Live);
    }
    let scope = HashSet::from([1]);
    let feed = rig.env.quotes.sibling();
    let mut memo = ValuationMemo::default();
    let mut value = |ledger: &Arc<PortfolioLedger>, publish: &dyn Fn()| {
        feed.update(1, ledger, &scope, PortfolioCurrency::Usd, true, rig.now);
        publish();
        // Before the first prices, and with them.
        for priced in [false, true] {
            if priced {
                wait_until("no prices", || !feed.is_working());
            }
            let projection = feed.state().projection.filter(|_| priced);
            assert_eq!(projection.is_some(), priced);
            let kept = memo.get(ledger, projection.as_ref(), &scope, rig.now);
            let expected = projection.as_ref().map_or_else(
                || {
                    let entered = ledger.snapshot().transactions.iter();
                    entered.filter(|tx| tx.portfolio_id == 1).cloned().collect()
                },
                |_| {
                    build_projection(
                        ledger.snapshot(),
                        &scope,
                        PortfolioCurrency::Usd,
                        &rig.book,
                        &*rig.fx,
                        rig.now,
                    )
                    .expect("a projection")
                    .transactions
                    .to_vec()
                },
            );
            assert_eq!(**kept.transactions(), expected);
        }
    };
    let before = rig.host().ledger();
    let publish = || {
        let mut snapshot = before.snapshot().clone();
        let mut row = snapshot.transactions[0].clone();
        (row.id, row.portfolio_id) = (9_000, 1);
        row.kind = PortfolioTransactionType::Reward;
        snapshot.transactions.push(row);
        rig.host().replace_ledger(PortfolioLedger::new(snapshot));
    };
    value(&before, &publish);
    let after = rig.host().ledger();
    assert!(!Arc::ptr_eq(&before, &after));
    value(&after, &|| {});
}

#[test]
fn an_error_is_worded_in_the_language_in_use() {
    // A market nobody can hold is the one refusal whose words are translated.
    let error = PortfolioError::NotHoldable;
    let said = |locale| with_locale(locale, || error.message());
    assert_ne!(said(Locale::ENGLISH), said(Locale::PSEUDO));
    // The valuation keeps the error, not its words.
    let mut dice = Dice(3);
    let mut start = ledger(&mut dice);
    start.transactions.retain(|tx| !tx.kind.adds_quantity());
    let mut rig = Rig::new(&start);
    rig.show(CardKind::Allocation, None, PortfolioHistoryRange::OneMonth);
    rig.compare("a ledger of sales alone");
    let shown = &mut rig.cards[0];
    let data = rig
        .env
        .view_at(&mut shown.runtime, &shown.card, &rig.ctx, rig.now);
    assert!(data.holdings.is_empty() && data.error.is_some());
}

#[test]
fn an_empty_or_unreadable_ledger_shows_no_portfolio() {
    let mut rig = Rig::new(&PortfolioLedgerSnapshot::default());
    rig.show(CardKind::Value, None, PortfolioHistoryRange::OneMonth);
    rig.compare("an empty ledger");

    let store = Store::open_in_memory().expect("open store");
    store
        .raw_connection()
        .execute_batch("DROP TABLE portfolio_transaction")
        .expect("break it");
    let host = PortfolioHost::load(Arc::new(Mutex::new(store)));
    assert!(host.load_failed());
    rig.env.host = Arc::new(Mutex::new(host));
    rig.compare("an unreadable ledger");
}
