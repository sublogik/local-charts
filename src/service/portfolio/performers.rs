//! Candle fetching behind the Top Performers card: how each holding's market moved since a
//! starting time. Holdings only carry today's and yesterday's price, so a longer range needs the
//! market's own candles. The ranking is `model::portfolio::card::performance`; this is the
//! blocking provider boundary, a small cache, and the worker bookkeeping around them.
//!
//! Fetches run on `service::work_queue` threads and land in the cache, which the UI reads each
//! frame; a result never arrives over a channel the card has to drain.

use crate::model::portfolio::PortfolioAsset;
use crate::model::portfolio::card::AssetMove;
use crate::model::portfolio::history::DAY_MS;
use crate::service::cache::{display, memory};
use crate::service::notify::Notify;
use crate::service::portfolio::daily::daily_candles;
use crate::service::portfolio::history::fetch_all;
use local_charts_market_core::cache::{Budget, Class, Resident};
use local_charts_market_core::lock::lock;
use local_charts_market_core::{Kline, Timeframe};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A move this old is shown while it is fetched again.
const FRESH_MS: i64 = 5 * 60 * 1_000;
/// A failed fetch waits this long before the next attempt.
const RETRY_MS: i64 = 60 * 1_000;
/// Up to this long a range is compared on hourly candles, beyond it on daily ones.
const HOURLY_SPAN_MS: i64 = 36 * 60 * 60 * 1_000;
const HOUR_MS: i64 = 60 * 60 * 1_000;

/// One asset and the time to compare it from.
#[derive(Clone, Debug, PartialEq)]
pub struct MoveRequest {
    pub asset: PortfolioAsset,
    /// Epoch milliseconds: the start of the range, or when the asset was first bought if later.
    pub since_ms: i64,
}

/// What the feed knows right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moves {
    pub moves: HashMap<String, AssetMove>,
    /// Some asset has no answer yet (still being fetched).
    pub loading: bool,
}

type Fetcher = dyn Fn(&PortfolioAsset, i64, i64) -> Option<AssetMove> + Send + Sync;

/// An asset and the bucketed start time its answer was computed for.
type Key = (String, i64);

struct Entry {
    fetched_ms: i64,
    movement: AssetMove,
}

#[derive(Default)]
struct State {
    cache: HashMap<Key, Resident<Entry>>,
    // A retry deadline must survive eviction, including a closed card.
    failed: HashMap<Key, i64>,
    in_flight: HashMap<Key, Arc<display::Delivery>>,
}

/// Cheap shared handle; every Top Performers card reads through the same cache, so two cards on
/// one portfolio fetch once.
#[derive(Clone)]
pub struct PerformerFeed {
    state: Arc<Mutex<State>>,
    fetcher: Arc<Fetcher>,
    pool: Budget,
}

impl Default for PerformerFeed {
    fn default() -> Self {
        Self::with_fetcher(Arc::new(candle_move))
    }
}

impl PerformerFeed {
    pub(crate) fn with_fetcher(fetcher: Arc<Fetcher>) -> Self {
        Self {
            state: Arc::default(),
            fetcher,
            pool: memory().clone(),
        }
    }

    /// The moves known for `requests`, starting a fetch for any that are missing or stale. Call
    /// every frame the card shows; it repaints itself when a fetch lands.
    pub fn moves(&self, notify: impl Into<Notify>, requests: &[MoveRequest], now_ms: i64) -> Moves {
        let mut result = Moves::default();
        let mut wanted: Vec<(Key, MoveRequest)> = Vec::new();
        let mut batch = None;
        {
            let mut state = lock(&self.state);
            for request in requests {
                let key = key_for(request, now_ms);
                match state.cache.get(&key).and_then(Resident::get) {
                    Some(entry) => {
                        display::show(&entry);
                        result
                            .moves
                            .insert(request.asset.key.clone(), entry.movement);
                        if now_ms.saturating_sub(entry.fetched_ms) < FRESH_MS {
                            continue;
                        }
                    }
                    None if state
                        .failed
                        .get(&key)
                        .is_some_and(|&at| now_ms.saturating_sub(at) < RETRY_MS) =>
                    {
                        continue;
                    }
                    None => result.loading = true,
                }
                if let Some(job) = state.in_flight.get(&key) {
                    job.join();
                } else {
                    let delivery = batch.get_or_insert_with(|| Arc::new(display::requested()));
                    state.in_flight.insert(key.clone(), delivery.clone());
                    wanted.push((key, request.clone()));
                }
            }
        }
        if let Some(delivery) = batch {
            let shared = Arc::clone(&self.state);
            let fetcher = Arc::clone(&self.fetcher);
            let notify = notify.into();
            let pool = self.pool.clone();
            crate::service::work_queue::submit(move || {
                refresh(&shared, fetcher.as_ref(), &wanted, now_ms, &pool, &delivery);
                delivery.wake();
                notify.notify();
            });
        }
        result
    }
}

fn refresh(
    shared: &Mutex<State>,
    fetcher: &Fetcher,
    wanted: &[(Key, MoveRequest)],
    now_ms: i64,
    pool: &Budget,
    delivery: &display::Delivery,
) {
    let assets: Vec<PortfolioAsset> = wanted
        .iter()
        .map(|(_, request)| request.asset.clone())
        .collect();
    let since: HashMap<&str, i64> = wanted
        .iter()
        .map(|(_, request)| (request.asset.key.as_str(), request.since_ms))
        .collect();
    let fetched = fetch_all(&assets, |asset| {
        let since_ms = since.get(asset.key.as_str()).copied()?;
        fetcher(asset, since_ms, now_ms)
    });
    let mut state = lock(shared);
    state.cache.retain(|_, entry| entry.is_resident());
    state
        .failed
        .retain(|_, at| now_ms.saturating_sub(*at) < RETRY_MS);
    for (key, request) in wanted {
        state.in_flight.remove(key);
        let Some(&movement) = fetched.get(&request.asset.key) else {
            state.cache.remove(key);
            state.failed.insert(key.clone(), now_ms);
            continue;
        };
        state.failed.remove(key);
        let answer = Arc::new(Entry {
            fetched_ms: now_ms,
            movement,
        });
        delivery.hold(&answer);
        let bytes = key.0.len() + size_of::<(Key, Entry)>();
        state
            .cache
            .insert(key.clone(), pool.keep(Class::Parsed, bytes, answer));
    }
}

/// An hour-long range changes by the half hour, a longer one by the day, so a card doesn't ask
/// for new candles every frame while its start time creeps forward.
fn key_for(request: &MoveRequest, now_ms: i64) -> Key {
    let bucket = if now_ms - request.since_ms <= HOURLY_SPAN_MS {
        HOUR_MS / 2
    } else {
        DAY_MS
    };
    (
        request.asset.key.clone(),
        request.since_ms.div_euclid(bucket) * bucket,
    )
}

/// The provider fetch: hourly candles for a day or so, daily ones for anything longer.
fn candle_move(asset: &PortfolioAsset, since_ms: i64, now_ms: i64) -> Option<AssetMove> {
    let bars = if now_ms - since_ms <= HOURLY_SPAN_MS {
        let hours = ((now_ms - since_ms).max(0) / HOUR_MS) as u32 + 4;
        let mut bars = crate::service::fetch_current(
            asset.source,
            asset.market_symbol(),
            Timeframe::HOUR_1,
            hours,
        )
        .unwrap_or_default();
        bars.sort_by_key(|bar| bar.open_time);
        bars
    } else {
        daily_candles(asset, since_ms, now_ms)
            .map(|daily| daily.bars)
            .unwrap_or_default()
    };
    movement(&bars, since_ms)
}

/// Where the market stood at `since_ms` (the close of the last candle that ended by then, else
/// the open of the first one) and where it stands now. `bars` ascend by time.
pub fn movement(bars: &[Kline], since_ms: i64) -> Option<AssetMove> {
    let latest = bars.last()?.close;
    let start = bars
        .iter()
        .rev()
        .find(|bar| bar.close_time <= since_ms)
        .map(|bar| bar.close)
        .or_else(|| bars.first().map(|bar| bar.open))?;
    (start > 0.0 && start.is_finite() && latest.is_finite()).then_some(AssetMove { start, latest })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::portfolio::PortfolioCurrency;
    use crate::service::work_queue::wait_until;
    use local_charts_market_core::DataSource;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn asset(symbol: &str) -> PortfolioAsset {
        PortfolioAsset {
            key: format!("binance:{symbol}USDT"),
            symbol: format!("{symbol}/USDT"),
            name: symbol.to_owned(),
            source: DataSource::Binance,
            quote_currency: PortfolioCurrency::Usd,
            metadata: HashMap::new(),
        }
    }

    fn bar(open_time: i64, close_time: i64, open: f64, close: f64) -> Kline {
        Kline {
            open_time,
            close_time,
            open,
            high: open.max(close),
            low: open.min(close),
            close,
            volume: 1.0,
        }
    }

    fn request(symbol: &str, since_ms: i64) -> MoveRequest {
        MoveRequest {
            asset: asset(symbol),
            since_ms,
        }
    }

    #[test]
    fn old_candles_of_a_continuous_future_move_nothing() {
        use crate::service::chart_fixture::Roll;
        use std::sync::atomic::AtomicI64;
        const ZQA: &str = "ZQA@CME.USD.CONTFUT.9200000";
        /// Wednesday 2026-12-16 10:31:30 in New York.
        static CLOCK: AtomicI64 = AtomicI64::new(1_797_435_090_000);
        let desk = Roll::start(ZQA, || CLOCK.load(Ordering::SeqCst));
        let asset = PortfolioAsset {
            key: format!("ibkr:{ZQA}"),
            source: DataSource::Ibkr,
            ..asset("ZQA")
        };
        // The day's movers, the week's and the portfolio's own day.
        let read = |ms: i64| {
            let now = CLOCK.fetch_add(ms, Ordering::SeqCst) + ms;
            desk.fake.set_now(now / 1_000);
            [
                candle_move(&asset, now - DAY_MS, now).is_some(),
                candle_move(&asset, now - 7 * DAY_MS, now).is_some(),
                crate::service::portfolio::history::intraday_bars(&asset).is_some(),
            ]
        };
        assert_eq!(read(0), [true; 3]);
        desk.fake.options().refuse_history = Some((162, "HMDS query returned no data"));
        assert_eq!(read(4 * HOUR_MS), [false; 3]);
        desk.fake.options().refuse_history = None;
        assert_eq!(read(16_000), [true; 3]);
    }

    /// Calls until nothing is loading, so a test sees the worker's answer.
    fn settle(feed: &PerformerFeed, requests: &[MoveRequest], now_ms: i64) -> Moves {
        let mut moves = None;
        wait_until("the moves never loaded", || {
            let read = feed.moves(Notify::new(|| {}), requests, now_ms);
            let loaded = !read.loading;
            moves = Some(read);
            loaded
        });
        moves.expect("read at least once")
    }

    #[test]
    fn the_start_is_the_close_of_the_last_candle_that_ended_by_then() {
        let bars = [
            bar(0, 99, 10.0, 11.0),
            bar(100, 199, 11.0, 12.0),
            bar(200, 299, 12.0, 15.0),
        ];
        let result = movement(&bars, 200).unwrap();
        assert_eq!((result.start, result.latest), (12.0, 15.0));
    }

    #[test]
    fn an_asset_younger_than_the_range_starts_at_its_first_open() {
        let bars = [bar(100, 199, 11.0, 12.0), bar(200, 299, 12.0, 15.0)];
        assert_eq!(movement(&bars, 0).unwrap().start, 11.0);
        assert_eq!(movement(&[], 0), None);
        assert_eq!(movement(&[bar(0, 99, 0.0, 1.0)], 0), None);
    }

    #[test]
    fn a_range_is_bucketed_so_it_does_not_refetch_as_time_creeps() {
        let now = 40 * DAY_MS;
        let a = key_for(&request("BTC", now - 7 * DAY_MS + 1_000), now);
        let b = key_for(&request("BTC", now - 7 * DAY_MS + 60_000), now);
        assert_eq!(a, b);
        let day = key_for(&request("BTC", now - DAY_MS + 1_000), now);
        let later = key_for(&request("BTC", now - DAY_MS + 2 * 60_000), now);
        assert_eq!(day, later);
        assert_ne!(
            key_for(&request("BTC", now - 7 * DAY_MS), now).1,
            key_for(&request("BTC", now - 30 * DAY_MS), now).1
        );
    }

    #[test]
    fn answers_are_cached_per_asset_and_start() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let feed = PerformerFeed::with_fetcher(Arc::new(move |_, _, _| {
            counter.fetch_add(1, Ordering::SeqCst);
            Some(AssetMove {
                start: 1.0,
                latest: 2.0,
            })
        }));
        let now = 100 * DAY_MS;
        let requests = [
            request("BTC", now - 7 * DAY_MS),
            request("BTC", now - 7 * DAY_MS),
            request("ETH", now - 7 * DAY_MS),
        ];
        let first = settle(&feed, &requests, now);
        assert_eq!(first.moves.len(), 2);
        let again = settle(&feed, &requests, now + 1_000);
        assert_eq!(again.moves.len(), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2, "fresh answers are reused");
        settle(&feed, &[request("BTC", now - 30 * DAY_MS)], now);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "another range is another answer"
        );
    }

    #[test]
    fn a_failed_fetch_is_not_an_answer_and_waits_before_retrying() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let mut feed = PerformerFeed::with_fetcher(Arc::new(move |_, _, _| {
            counter.fetch_add(1, Ordering::SeqCst);
            None
        }));
        feed.pool = Budget::new(0);
        let now = 100 * DAY_MS;
        let requests = [request("BTC", now - 7 * DAY_MS)];
        let first = settle(&feed, &requests, now);
        assert!(first.moves.is_empty() && !first.loading);
        settle(&feed, &requests, now + 1_000);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        settle(&feed, &requests, now + RETRY_MS + 1);
        // The retry runs on a worker; wait for it to land.
        wait_until("the retry never ran", || calls.load(Ordering::SeqCst) >= 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_move_can_be_read_under_pressure_then_refetched_after_the_card_closes() {
        let mut feed = PerformerFeed::with_fetcher(Arc::new(|_, _, _| {
            Some(AssetMove {
                start: 1.,
                latest: 2.,
            })
        }));
        feed.pool = Budget::new(0);
        let now = 100 * DAY_MS;
        let requests = [request("ABC", now - DAY_MS)];
        let mut window = display::Window::default();
        let (wake, _) = crate::service::notify::counting::counter();
        window.begin(wake.clone());
        assert_eq!(settle(&feed, &requests, now).moves.len(), 1);
        window.end();
        window.begin(wake.clone());
        let result = feed.moves(wake.clone(), &requests, now);
        window.end();
        feed.pool.trim();
        assert!(!result.loading);
        assert!(feed.pool.bytes() > 0);
        window.begin(wake);
        window.end();
        feed.pool.trim();
        assert_eq!(feed.pool.bytes(), 0);
    }

    #[test]
    fn a_second_card_can_collect_a_move_after_the_requesting_card_closes() {
        let (tx, rx) = std::sync::mpsc::channel();
        let release = Arc::new(Mutex::new(rx));
        let mut feed = PerformerFeed::with_fetcher(Arc::new(move |_, _, _| {
            lock(&release)
                .recv_timeout(std::time::Duration::from_secs(8))
                .unwrap();
            Some(AssetMove {
                start: 1.,
                latest: 2.,
            })
        }));
        feed.pool = Budget::new(0);
        let now = 100 * DAY_MS;
        let requests = [request("ABC", now - DAY_MS)];
        let (wake, calls) = crate::service::notify::counting::counter();
        let mut first = display::Window::default();
        let mut second = display::Window::default();
        for window in [&mut first, &mut second] {
            window.begin(wake.clone());
            assert!(feed.moves(Notify::new(|| {}), &requests, now).loading);
            window.end();
        }
        drop(first);
        tx.send(()).unwrap();
        wait_until("the second card was never notified", || {
            calls.load(Ordering::SeqCst) > 0
        });
        feed.pool.trim();
        second.begin(wake.clone());
        let answer = feed.moves(wake, &requests, now);
        second.end();
        assert_eq!(answer.moves.len(), 1);
    }
}
