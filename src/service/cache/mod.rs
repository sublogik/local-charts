//! Candles held in memory by `(source, symbol, session, timeframe)`, in front of the slow providers.
//!
//! A refresh is not a download: a held series is brought up to date by asking for its last few
//! candles only (`TAIL_LIMIT`), which turns Coinbase's weekly fold (a dozen paged requests) and
//! GeckoTerminal's rate-limited pool lookups into one call. Concurrent requests for the same series
//! share one network call (single flight), so two charts of one pool, or a chart and a Pine
//! `request.security`, do not spend the limiter twice.

pub mod control;
pub mod disk;
pub(crate) mod display;
pub mod lookup;

use crate::service::for_source;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::candles::{CandleRequest, Span, TAIL_LIMIT};
use local_charts_market::venue::info::Caching;
use local_charts_market_core::DataSource;
use local_charts_market_core::cache::{Budget, Class, Resident};
use local_charts_market_core::market::history;
use local_charts_market_core::{Kline, Listing, Timeframe, VenueSymbol};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// For what no chart, list or pending write uses at the moment: the candles of several layouts just
/// left, with room for marks, pictures and lookups. Everyone can borrow unused space.
pub(crate) fn memory() -> &'static Budget {
    static MEMORY: OnceLock<Budget> = OnceLock::new();
    MEMORY.get_or_init(|| Budget::new(32 * 1024 * 1024))
}

/// Sweep dead keys in batches instead of scanning the index on every insert.
const SWEEP_AT: usize = 64;
/// A series older than this is fetched whole again rather than patched.
const MAX_PATCH_AGE: Duration = Duration::from_secs(600);

/// How one source's candles are cached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Policy {
    /// Candles younger than this are served without a request.
    pub fresh: Duration,
}

/// The series worth holding, and for how long they are served as they are: what the venue says of
/// its own series (`Caching`). The line charts are small and not held.
pub fn policy(listing: impl Into<Listing>, timeframe: Timeframe) -> Option<Policy> {
    let listing = listing.into();
    let fresh = match for_source(listing.source).info().caching {
        Caching::Never => return None,
        Caching::Always(fresh) => fresh,
        Caching::WhenFolded => listing
            .plan(timeframe)
            .is_some_and(|plan| !plan.is_native())
            .then_some(Duration::ZERO)?,
    };
    Some(Policy { fresh })
}

struct Entry {
    fetched: Instant,
    /// The `limit` the series was fetched for: a request for more cannot be answered from it.
    requested: u32,
    candles: Resident<Vec<Kline>>,
}

#[derive(Default)]
struct Held {
    entries: HashMap<String, Entry>,
    flights: HashMap<String, Weak<Flight>>,
}

/// A weak index lets the last caller release the answer even when several
/// finish together. There is no idle pin between requests.
struct Flight {
    pool: Budget,
    turn: Mutex<Option<Arc<Vec<Kline>>>>,
}

impl Drop for Flight {
    fn drop(&mut self) {
        let answer = self
            .turn
            .get_mut()
            .unwrap_or_else(|poison| poison.into_inner());
        if answer.take().is_some() {
            self.pool.trim();
        }
    }
}

fn held() -> &'static Mutex<Held> {
    static HELD: OnceLock<Mutex<Held>> = OnceLock::new();
    HELD.get_or_init(Mutex::default)
}

fn key(symbol: &VenueSymbol, timeframe: Timeframe) -> String {
    let source = symbol.source();
    let id = source.id_key(symbol.as_str());
    let mut key = format!("{source:?}:{id}:{:?}:{timeframe}", symbol.session());
    if !symbol.continuous_adjustment().is_as_traded() {
        key.push_str(":adj=");
        key.push_str(symbol.continuous_adjustment().cache_tag());
    }
    if !symbol.close_basis().is_last_trade() {
        key.push_str(":close=");
        key.push_str(symbol.close_basis().cache_tag());
    }
    // A test desk owns its own TWS connection. Switching the shared router between
    // Desktop and TWS must only invalidate candles fetched through that router.
    #[cfg(test)]
    if source == DataSource::Ibkr
        && let Some(port) = crate::service::chart_fixture::roll_port(symbol.as_str())
    {
        return format!("desk:{port}:{key}");
    }
    key
}

/// The newest `limit` candles of `candles`.
fn newest(candles: &[Kline], limit: u32) -> Vec<Kline> {
    let start = candles.len().saturating_sub(limit as usize);
    candles[start..].to_vec()
}

/// `candles` brought up to date with `tail`, a fetch of its end. `None` when the tail does not
/// reach back to the series (the gap between them is unknown), so it must be fetched whole.
///
/// Across the overlap the tail's copy of a candle wins, and a candle the series holds that the tail
/// lacks stays: a tail with a gap in it does not erase what is already known.
fn patched(candles: &[Kline], tail: &[Kline]) -> Option<Vec<Kline>> {
    let (last, first) = (candles.last()?, tail.first()?);
    // The tail must start inside the series and not end before it does.
    if first.open_time > last.open_time || tail.last()?.open_time < last.open_time {
        return None;
    }
    let keep = candles.partition_point(|candle| candle.open_time < first.open_time);
    let mut merged = candles[..keep].to_vec();
    let mut overlap = candles[keep..].iter().peekable();
    for candle in tail {
        while let Some(held) = overlap.next_if(|held| held.open_time < candle.open_time) {
            merged.push(held.clone());
        }
        overlap.next_if(|held| held.open_time == candle.open_time);
        merged.push(candle.clone());
    }
    Some(merged)
}

/// [`patched`] for a series that a roll or a correction can restate: only where `tail` has the prices
/// held.
fn patched_if_same(candles: &[Kline], tail: &[Kline]) -> Option<Vec<Kline>> {
    history::agrees(candles, tail)
        .then(|| patched(candles, tail))
        .flatten()
}

/// How a held series is brought up to date with a fetch of its end.
type Patch = fn(&[Kline], &[Kline]) -> Option<Vec<Kline>>;

/// Candles for `symbol`/`timeframe` through `fetch`, which asks the provider for a `limit`.
///
/// Capture age and rows together. An eviction or a refresh after the read
/// must never make an older answer look new to the chart.
///
/// Fresh candles are served as they are; older ones are patched with `fetch(TAIL_LIMIT)`; anything
/// else, or a tail that failed for a reason that a longer request may not have, is fetched whole.
/// Calls for one series wait for each other, and the later ones find what the first brought.
pub fn fetch(
    symbol: &VenueSymbol,
    timeframe: Timeframe,
    limit: u32,
    policy: Policy,
    fetch: impl Fn(u32) -> Result<Vec<Kline>, ProviderError>,
) -> Result<(Vec<Kline>, Duration), ProviderError> {
    fetch_series(
        symbol.source(),
        key(symbol, timeframe),
        limit,
        policy,
        Some(if symbol.source().rolls(symbol.as_str()) {
            patched_if_same
        } else {
            patched
        }),
        fetch,
    )
}

/// Share only complete adjusted snapshots. Even one new distribution can rewrite the
/// whole preceding series. An incremental patch would silently mix two price bases.
pub(super) fn fetch_adjusted_daily(
    request: &CandleRequest<'_>,
    fetch: impl Fn() -> Result<Vec<Kline>, ProviderError>,
) -> Result<Vec<Kline>, ProviderError> {
    let now = crate::clock::now_ms();
    let bounds = match request.span {
        Span::Latest(_) => None,
        Span::Between {
            start_ms, end_ms, ..
        } => Some((start_ms, (end_ms < now).then_some(end_ms))),
    };
    let source = request.symbol.source();
    let revision =
        crate::service::keychain::api_keys::key_stamp(source).map(|stamp| stamp.revision);
    let session = local_charts_market_core::market::session::local_day(now);
    let key = format!(
        "{}:dividends:{revision:?}:{session}:{bounds:?}",
        key(request.symbol, request.timeframe)
    );
    fetch_series(
        source,
        key,
        request.span.count().min(u32::MAX as usize) as u32,
        Policy {
            fresh: Duration::from_secs(30),
        },
        None,
        |_| fetch(),
    )
    .map(|(candles, _)| candles)
}

/// Join any in-flight fetch first, then replace the full opening page.
/// A prior response (even one arriving after the request) or a cached
/// tail cannot count as the result of a manual reload.
pub(super) fn reload(
    symbol: &VenueSymbol,
    timeframe: Timeframe,
    limit: u32,
    fetch: impl Fn(u32) -> Result<Vec<Kline>, ProviderError>,
) -> Result<(Vec<Kline>, Duration), ProviderError> {
    fetch_series(
        symbol.source(),
        key(symbol, timeframe),
        limit,
        Policy {
            fresh: Duration::ZERO,
        },
        None,
        fetch,
    )
}

fn fetch_series(
    source: DataSource,
    key: String,
    limit: u32,
    policy: Policy,
    patch: Option<Patch>,
    fetch: impl Fn(u32) -> Result<Vec<Kline>, ProviderError>,
) -> Result<(Vec<Kline>, Duration), ProviderError> {
    // Forgetting a source retires every flight of that source, even when there
    // was no previous entry. Retry once on the new flight so callers can join it.
    for _ in 0..2 {
        let flight = {
            let mut held = held()
                .lock()
                .map_err(|_| ProviderError::interrupted(source))?;
            held.join(memory(), &key)
        };
        let mut handoff = flight
            .turn
            .lock()
            .map_err(|_| ProviderError::interrupted(source))?;

        let current = {
            let held = held()
                .lock()
                .map_err(|_| ProviderError::interrupted(source))?;
            if !held.current(&key, &flight) {
                continue;
            }
            held.entries
                .get(&key)
                .filter(|entry| entry.requested >= limit)
                .and_then(|entry| {
                    Some((
                        entry.fetched.elapsed(),
                        entry.requested,
                        entry.candles.get()?,
                    ))
                })
        };
        let mut keep =
            |requested, candles| store(&key, &flight, &mut handoff, requested, candles, limit);
        if let Some((age, requested, candles)) = current {
            if age < policy.fresh {
                return Ok((newest(&candles, limit), age));
            }
            if let Some(patch) = patch
                && age < MAX_PATCH_AGE
            {
                match fetch(TAIL_LIMIT) {
                    Ok(tail) => {
                        if let Some(merged) = patch(&candles, &tail) {
                            match keep(requested, merged) {
                                Some(shown) => return Ok((shown, Duration::ZERO)),
                                None => continue,
                            }
                        }
                    }
                    // A longer request has the same rate limit, symbol and plan.
                    Err(error)
                        if error.is_rate_limited()
                            || matches!(
                                error.kind,
                                ErrorKind::OvernightUnavailable
                                    | ErrorKind::NotInPlan
                                    | ErrorKind::UnknownSymbol
                            ) =>
                    {
                        return Err(error);
                    }
                    // A window that holds no bar (a weekend) or a failed short request says nothing
                    // about the series: the whole fetch decides.
                    Err(_) => {}
                }
            }
        }
        if let Some(shown) = keep(limit, fetch(limit)?) {
            return Ok((shown, Duration::ZERO));
        }
    }
    Err(ProviderError::interrupted(source))
}

/// Returns the newest `limit` candles only if they still belong to this flight.
fn store(
    key: &str,
    flight: &Arc<Flight>,
    handoff: &mut Option<Arc<Vec<Kline>>>,
    requested: u32,
    mut candles: Vec<Kline>,
    limit: u32,
) -> Option<Vec<Kline>> {
    // A series stays as long as it was asked for, however many buckets arrived since.
    if candles.len() > requested as usize {
        candles.drain(..candles.len() - requested as usize);
    }
    let shown = newest(&candles, limit);
    held()
        .lock()
        .ok()?
        .publish(key, flight, handoff, requested, candles)
        .then_some(shown)
}

impl Held {
    fn join(&mut self, pool: &Budget, key: &str) -> Arc<Flight> {
        if let Some(flight) = self.flights.get(key).and_then(Weak::upgrade) {
            return flight;
        }
        if self.flights.len() > SWEEP_AT * 4 {
            self.flights.retain(|_, flight| flight.strong_count() > 0);
        }
        let flight = Arc::new(Flight {
            pool: pool.clone(),
            turn: Mutex::default(),
        });
        self.flights.insert(key.to_owned(), Arc::downgrade(&flight));
        flight
    }

    fn current(&self, key: &str, flight: &Arc<Flight>) -> bool {
        self.flights
            .get(key)
            .is_some_and(|now| now.as_ptr() == Arc::as_ptr(flight))
    }

    fn publish(
        &mut self,
        key: &str,
        flight: &Arc<Flight>,
        handoff: &mut Option<Arc<Vec<Kline>>>,
        requested: u32,
        candles: Vec<Kline>,
    ) -> bool {
        // A late reply must neither be served nor replace the new program's answer.
        if !self.current(key, flight) {
            return false;
        }
        let rows = Arc::new(candles);
        // Joined callers own the only other strong references to this flight.
        *handoff = (Arc::strong_count(flight) > 1).then(|| rows.clone());
        self.remember(&flight.pool, key, requested, rows);
        true
    }

    fn remember(&mut self, pool: &Budget, key: &str, requested: u32, candles: Arc<Vec<Kline>>) {
        self.entries.remove(key);
        if self.entries.len() >= SWEEP_AT {
            self.entries.retain(|_, entry| entry.candles.is_resident());
        }
        let bytes = candles.capacity() * size_of::<Kline>() + key.len() + size_of::<Entry>();
        let candles = pool.keep(Class::Candles, bytes, candles);
        self.entries.insert(
            key.to_owned(),
            Entry {
                fetched: Instant::now(),
                requested,
                candles,
            },
        );
    }
}

/// Forgets every series of `source`: what was held of it is wrong, and so is what a fetch that is
/// under way began with.
pub fn forget_source(source: DataSource) {
    let prefix = format!("{source:?}:");
    forget_where(|key| key.starts_with(&prefix));
}

/// Forgets every series (the user cleared the cache).
pub fn clear() {
    super::ibkr::preview::clear_memory();
    forget_where(|_| true);
}

fn forget_where(forget: impl Fn(&str) -> bool) {
    if let Ok(mut held) = held().lock() {
        held.entries.retain(|key, _| !forget(key));
        held.flights.retain(|key, _| !forget(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market::ports::http;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn candle(open_time: i64, close: f64) -> Kline {
        Kline {
            open_time,
            close_time: open_time + 9,
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
        }
    }

    fn series(times: std::ops::Range<i64>) -> Vec<Kline> {
        times.map(|time| candle(time * 10, time as f64)).collect()
    }

    const STALE: Policy = Policy {
        fresh: Duration::ZERO,
    };
    const LONG: Policy = Policy {
        fresh: Duration::from_secs(3_600),
    };

    #[test]
    fn futures_adjustment_and_close_basis_never_poison_each_other_in_cache() {
        use local_charts_market_core::{CloseBasis, ContinuousAdjustment};
        let cont = "MES@CME.USD.CONTFUT.711280073";
        let day = Timeframe::DAY_1;
        let as_traded_last = VenueSymbol::new(DataSource::Ibkr, cont);
        let back_adj_last = as_traded_last
            .clone()
            .with_continuous_adjustment(ContinuousAdjustment::BackAdjusted);
        let as_traded_settle = as_traded_last
            .clone()
            .with_close_basis(CloseBasis::Settlement);
        let back_adj_settle = back_adj_last
            .clone()
            .with_close_basis(CloseBasis::Settlement);

        let keys = [
            key(&as_traded_last, day),
            key(&back_adj_last, day),
            key(&as_traded_settle, day),
            key(&back_adj_settle, day),
        ];
        // All four keys are deterministic and pairwise distinct.
        for i in 0..keys.len() {
            for j in (i + 1)..keys.len() {
                assert_ne!(keys[i], keys[j], "keys {i} and {j} collided: {:?}", keys);
            }
        }
        // Populate each under distinct close values and verify zero cross-bleed.
        for (idx, sym) in [
            &as_traded_last,
            &back_adj_last,
            &as_traded_settle,
            &back_adj_settle,
        ]
        .into_iter()
        .enumerate()
        {
            let base = (idx as i64 + 1) * 100;
            let (bars, _) = fetch(sym, day, 5, LONG, |_| Ok(series(base..base + 5))).unwrap();
            assert_eq!(bars[0].close, base as f64);
        }
        for (idx, sym) in [
            &as_traded_last,
            &back_adj_last,
            &as_traded_settle,
            &back_adj_settle,
        ]
        .into_iter()
        .enumerate()
        {
            let base = (idx as i64 + 1) * 100;
            let (bars, _) = fetch(sym, day, 5, LONG, |_| panic!("expected cache hit")).unwrap();
            assert_eq!(bars[0].close, base as f64);
        }
        forget_where(|k| k.contains("MES@CME.USD.CONTFUT.711280073"));
    }

    #[test]
    fn adjusted_daily_is_shared_but_separate_from_regular_bars_and_historical_bounds() {
        let symbol = VenueSymbol::new(DataSource::Yahoo, "DIVCACHE");
        let day = Timeframe::DAY_1;
        let request = CandleRequest::latest(&symbol, day, 10);
        fetch(&symbol, day, 10, LONG, |_| Ok(series(100..110))).unwrap();
        let adjusted = fetch_adjusted_daily(&request, || Ok(series(1..11))).unwrap();
        assert_eq!(adjusted[0].close, 1.);
        let shorter = CandleRequest::latest(&symbol, day, 3);
        let hit =
            fetch_adjusted_daily(&shorter, || panic!("the longer answer covers this")).unwrap();
        assert_eq!(hit, adjusted[7..]);
        let older = CandleRequest::between(&symbol, day, 0, 60, 3);
        let older = fetch_adjusted_daily(&older, || Ok(series(3..6))).unwrap();
        assert_eq!(older.last().unwrap().close, 5.);
        let (regular, _) = fetch(&symbol, day, 10, LONG, |_| {
            panic!("must preserve regular history")
        })
        .unwrap();
        assert_eq!(regular[0].close, 100.);
    }

    #[test]
    fn adjusted_daily_replaces_the_entire_expired_snapshot_after_an_ex_date() {
        let source = DataSource::Yahoo;
        let key = "Yahoo:adjusted-revision".to_owned();
        fetch_series(source, key.clone(), 10, STALE, None, |_| Ok(series(10..20))).unwrap();
        let (repriced, _) = fetch_series(source, key, 10, STALE, None, |count| {
            assert_eq!(count, 10, "a tail would leave stale pre-dividend prices");
            Ok(series(1..11))
        })
        .unwrap();
        assert_eq!(repriced[0].close, 1.);
    }

    #[test]
    fn a_tail_that_reaches_the_series_replaces_its_end() {
        let held = series(0..10);
        let mut tail = series(8..12);
        tail[0].close = 99.0;
        let merged = patched(&held, &tail).expect("overlaps");
        let times: Vec<i64> = merged.iter().map(|c| c.open_time / 10).collect();
        assert_eq!(times, (0..12).collect::<Vec<_>>());
        assert_eq!(merged[8].close, 99.0, "the tail's copy of a candle wins");
        // A candle the tail skips stays: [2, 4] over [2, 3, 4] keeps 3.
        let gapped = [series(2..3), series(4..5)].concat();
        let merged = patched(&series(2..5), &gapped).expect("overlaps");
        let times: Vec<i64> = merged.iter().map(|c| c.open_time / 10).collect();
        assert_eq!(times, [2, 3, 4]);
        // One candle past the end still joins.
        assert!(patched(&held, &series(10..12)).is_none());
        assert!(patched(&held, &series(9..12)).is_some());
        assert!(
            patched(&held, &series(2..5)).is_none(),
            "a tail older than the series"
        );
        assert!(patched(&[], &tail).is_none());
        assert!(patched(&held, &[]).is_none());
    }

    #[test]
    fn fresh_candles_are_not_fetched_again_and_stale_ones_are_patched() {
        let calls = AtomicUsize::new(0);
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            calls.fetch_add(1, Ordering::SeqCst);
            asked.lock().unwrap().push(limit);
            Ok(if limit == TAIL_LIMIT {
                series(8..12)
            } else {
                series(0..10)
            })
        };
        let symbol = VenueSymbol::new(DataSource::Coinbase, "patch-test");
        let (first, _) = fetch(&symbol, Timeframe::HOUR_1, 10, LONG, provider).unwrap();
        assert_eq!(first.len(), 10);
        // Served from memory.
        fetch(&symbol, Timeframe::HOUR_1, 10, LONG, provider).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // No longer fresh: only the tail is asked for, and the series keeps its length.
        let (patched, _) = fetch(&symbol, Timeframe::HOUR_1, 10, STALE, provider).unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT]);
        assert_eq!(patched.len(), 10);
        assert_eq!(patched.last().unwrap().open_time, 110);
        // More than was held needs a whole fetch.
        fetch(&symbol, Timeframe::HOUR_1, 50, LONG, provider).unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 50]);
    }

    #[test]
    fn a_series_dropped_while_it_is_refreshed_is_read_whole_again() {
        let source = DataSource::Vci;
        let symbol = VenueSymbol::new(source, "DROPPED");
        let ask = |limit, answer: &dyn Fn(u32) -> Vec<Kline>| {
            fetch(&symbol, Timeframe::HOUR_1, limit, STALE, |count| {
                Ok(answer(count))
            })
        };
        let of = |price: f64| {
            let mut rows = series(0..10);
            rows.iter_mut().for_each(|row| row.close = price);
            rows
        };
        ask(10, &|_| of(1.0)).unwrap();
        // The tail comes from another program than the series.
        let asked = Mutex::new(Vec::new());
        let (read, age) = ask(10, &|count| {
            asked.lock().unwrap().push(count);
            if count == TAIL_LIMIT {
                forget_source(source);
                return of(2.0)[8..].to_vec();
            }
            of(2.0)
        })
        .unwrap();
        assert_eq!(age, Duration::ZERO);
        assert!(read.iter().all(|row| row.close == 2.0));
        assert_eq!(*asked.lock().unwrap(), [TAIL_LIMIT, 10]);
        // One that never holds still is a failure, and nothing of it is kept.
        let error = ask(20, &|_| {
            forget_source(source);
            of(3.0)
        });
        assert!(error.is_err());
        assert!(
            !held()
                .lock()
                .unwrap()
                .entries
                .contains_key(&key(&symbol, Timeframe::HOUR_1))
        );
    }

    #[test]
    fn a_tail_that_leaves_a_gap_is_followed_by_a_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            Ok(if limit == TAIL_LIMIT {
                series(50..54)
            } else {
                series(0..10)
            })
        };
        fetch(
            &VenueSymbol::new(DataSource::Alpaca, "gap-test"),
            Timeframe::DAY_1,
            10,
            STALE,
            provider,
        )
        .unwrap();
        fetch(
            &VenueSymbol::new(DataSource::Alpaca, "gap-test"),
            Timeframe::DAY_1,
            10,
            STALE,
            provider,
        )
        .unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 10]);
    }

    #[test]
    fn a_failed_tail_falls_back_to_a_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            if limit == TAIL_LIMIT {
                Err(ProviderError::refused(
                    local_charts_market_core::DataSource::Alpaca,
                    "No data in that window",
                ))
            } else {
                Ok(series(0..10))
            }
        };
        fetch(
            &VenueSymbol::new(DataSource::Alpaca, "tail-error-test"),
            Timeframe::HOUR_1,
            10,
            STALE,
            provider,
        )
        .unwrap();
        let refreshed = fetch(
            &VenueSymbol::new(DataSource::Alpaca, "tail-error-test"),
            Timeframe::HOUR_1,
            10,
            STALE,
            provider,
        );
        assert_eq!(refreshed.unwrap().0.len(), 10);
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 10]);
    }

    #[test]
    fn a_rate_limited_tail_is_an_error_without_a_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            if limit == TAIL_LIMIT {
                Err(ProviderError::http(
                    DataSource::Coinbase,
                    http::Error::Status(429),
                ))
            } else {
                Ok(series(0..10))
            }
        };
        fetch(
            &VenueSymbol::new(DataSource::Coinbase, "tail-limit-test"),
            Timeframe::HOUR_1,
            10,
            STALE,
            provider,
        )
        .unwrap();
        let refreshed = fetch(
            &VenueSymbol::new(DataSource::Coinbase, "tail-limit-test"),
            Timeframe::HOUR_1,
            10,
            STALE,
            provider,
        );
        assert!(refreshed.unwrap_err().is_rate_limited());
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT]);
    }

    #[test]
    fn an_overnight_refusal_does_not_repeat_either_feed_or_serve_stale_24h_rows() {
        use local_charts_market::error::ErrorKind;
        use local_charts_market_core::market::session::SessionMode;
        let market =
            VenueSymbol::new(DataSource::Alpaca, "DENIED").in_session(SessionMode::Hours24);
        fetch(&market, Timeframe::HOUR_1, 10, STALE, |_| Ok(series(0..10))).unwrap();
        let error = fetch(&market, Timeframe::HOUR_1, 10, STALE, |count| {
            assert_eq!(count, TAIL_LIMIT);
            Err(ProviderError::new(
                DataSource::Alpaca,
                ErrorKind::OvernightUnavailable,
            ))
        })
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::OvernightUnavailable);
    }

    #[test]
    fn a_failed_refresh_is_an_error_not_a_stale_answer() {
        let ok = |_: u32| Ok(series(0..10));
        fetch(
            &VenueSymbol::new(DataSource::Coinbase, "error-test"),
            Timeframe::HOUR_1,
            10,
            STALE,
            ok,
        )
        .unwrap();
        let broken = |_: u32| {
            Err(ProviderError::http(
                DataSource::Coinbase,
                http::Error::Network("down".to_owned()),
            ))
        };
        assert!(
            fetch(
                &VenueSymbol::new(DataSource::Coinbase, "error-test"),
                Timeframe::HOUR_1,
                10,
                STALE,
                broken
            )
            .is_err()
        );
    }

    #[test]
    fn concurrent_requests_for_one_series_make_one_call() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let calls = calls.clone();
                std::thread::spawn(move || {
                    fetch(
                        &VenueSymbol::new(DataSource::DexScreener, "flight-test"),
                        Timeframe::HOUR_1,
                        10,
                        LONG,
                        |_| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(60));
                            Ok(series(0..10))
                        },
                    )
                    .unwrap()
                    .0
                    .len()
                })
            })
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), 10);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn clearing_forgets_every_series() {
        let calls = AtomicUsize::new(0);
        let provider = |_: u32| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(series(0..10))
        };
        fetch(
            &VenueSymbol::new(DataSource::CoinGecko, "clear-test"),
            Timeframe::DAY_1,
            10,
            LONG,
            provider,
        )
        .unwrap();
        // Not `clear()`: the other tests share the table and run alongside this one.
        forget_where(|key| key.contains("clear-test"));
        fetch(
            &VenueSymbol::new(DataSource::CoinGecko, "clear-test"),
            Timeframe::DAY_1,
            10,
            LONG,
            provider,
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn each_source_is_held_for_the_time_it_always_was() {
        let fresh = |source: DataSource| {
            policy(source, Timeframe::HOUR_1).map(|policy| policy.fresh.as_secs())
        };
        let expected = [
            (DataSource::Binance, None),
            (DataSource::Coinbase, Some(0)),
            (DataSource::Okx, Some(0)),
            (DataSource::Kraken, None),
            (DataSource::Bybit, None),
            (DataSource::Bitget, None),
            (DataSource::KuCoin, None),
            (DataSource::BingX, None),
            (DataSource::Gate, None),
            (DataSource::Mexc, None),
            (DataSource::Bitvavo, None),
            (DataSource::Bitstamp, None),
            (DataSource::Bitpanda, Some(0)),
            (DataSource::Robinhood, Some(0)),
            (DataSource::Hyperliquid, Some(0)),
            (DataSource::CoinGecko, Some(120)),
            (DataSource::DexScreener, Some(30)),
            (DataSource::Alpaca, Some(0)),
            (DataSource::Yahoo, Some(0)),
            (DataSource::Ibkr, Some(0)),
            (DataSource::Schwab, Some(10)),
            (DataSource::Massive, Some(60)),
            (DataSource::Oanda, None),
            (DataSource::Tiingo, Some(1)),
            (DataSource::TwelveData, Some(30)),
            (DataSource::DxFeed, Some(0)),
            (DataSource::Biquote, None),
            (DataSource::MetaTrader, Some(0)),
            (DataSource::Deriv, Some(0)),
            (DataSource::Vci, Some(0)),
            (DataSource::Moex, Some(0)),
            (DataSource::CryptoCap, None),
            (DataSource::Polymarket, None),
            (DataSource::Kalshi, None),
            (DataSource::CoinMarketCap, None),
            (DataSource::Formula, Some(0)),
            (DataSource::Custom, None),
        ];
        assert_eq!(expected.map(|(source, _)| source), DataSource::ALL);
        for (source, held) in expected {
            assert_eq!(fresh(source), held, "{source:?}");
        }
    }

    #[test]
    fn binance_is_cached_only_where_a_series_is_folded_from_finer_candles() {
        for native in ["1m", "1h", "4h", "1d", "1w", "1M"] {
            let timeframe = Timeframe::parse(native).unwrap();
            assert!(policy(DataSource::Binance, timeframe).is_none(), "{native}");
        }
        for folded in ["22m", "3h", "3d", "2w", "3M", "1Y"] {
            let timeframe = Timeframe::parse(folded).unwrap();
            assert!(policy(DataSource::Binance, timeframe).is_some(), "{folded}");
        }
    }

    #[test]
    fn a_series_is_held_per_timeframe() {
        let key_of = |timeframe| {
            key(
                &VenueSymbol::new(DataSource::Coinbase, "BTC-USD"),
                timeframe,
            )
        };
        assert_eq!(key_of(Timeframe::DAY_1), key_of(Timeframe::DAY_1));
        assert_ne!(key_of(Timeframe::DAY_1), key_of(Timeframe::HOUR_1));
        // Lengths of one duration are two series: a calendar day is not 24 hours.
        assert_ne!(
            key_of(Timeframe::DAY_1),
            key_of(Timeframe::parse("24h").unwrap())
        );
        assert_ne!(
            key_of(Timeframe::parse("22m").unwrap()),
            key_of(Timeframe::parse("2m").unwrap())
        );
    }

    /// Rotate six pages of twelve markets. Keep the displayed page outside
    /// the cache, as a chart does. Count vector capacity, including any slack.
    #[test]
    #[ignore = "offline desk benchmark, run with --nocapture --test-threads=1"]
    fn light_bench_history() {
        let mut desk = Vec::new();
        for page in 0..6 {
            desk.clear();
            for chart in 0..12 {
                let first = (page * 12 + chart) * 5_000;
                let key = format!("bench:{page}:{chart}");
                desk.push(
                    fetch_series(DataSource::Yahoo, key, 5_000, LONG, None, |_| {
                        Ok(series(first..first + 5_000))
                    })
                    .unwrap()
                    .0,
                );
            }
        }
        let held = held().lock().unwrap();
        let retained = held
            .entries
            .values()
            .filter_map(|entry| entry.candles.get())
            .map(|candles| candles.capacity() * size_of::<Kline>())
            .sum::<usize>();
        eprintln!(
            "history: {retained} bytes cached, {} bars displayed",
            desk.iter().map(Vec::len).sum::<usize>()
        );
        for (i, bars) in desk.iter().enumerate() {
            let first = (60 + i as i64) * 5_000;
            assert_eq!(*bars, series(first..first + 5_000));
        }
    }

    #[test]
    fn forgetting_a_source_during_a_fetch_retires_its_answer() {
        let symbol = VenueSymbol::new(DataSource::Yahoo, "inflight-forget");
        let read = || {
            fetch(&symbol, Timeframe::DAY_1, 3, LONG, |_| Ok(series(10..13)))
                .unwrap()
                .0
        };
        let (answer, _) = fetch(&symbol, Timeframe::DAY_1, 3, LONG, |_| {
            forget_where(|key| key.contains("inflight-forget"));
            assert_eq!(read(), series(10..13));
            Ok(series(1..4))
        })
        .unwrap();
        assert_eq!(answer, series(10..13));
        assert_eq!(read(), series(10..13));
    }

    #[test]
    fn candle_capacity_shares_space_with_other_caches_and_a_reader_keeps_its_series() {
        let pool = Budget::new(1_400);
        let mut held = Held::default();
        held.remember(&pool, "one", 10, Arc::new(series(0..10)));
        let reader = held.entries["one"].candles.get().unwrap();
        let mut large = series(10..20);
        large.reserve_exact(10);
        held.remember(&pool, "two", 10, Arc::new(large));
        let logo = pool.keep(Class::Pictures, 500, Arc::new(42));
        assert!(held.entries["two"].candles.get().is_none());
        assert!(logo.is_resident());
        assert_eq!(*reader, series(0..10));
    }

    #[test]
    fn the_answer_keeps_its_age_when_the_cache_is_evicted_or_replaced() {
        let symbol = VenueSymbol::new(DataSource::Yahoo, "age-after-eviction");
        let tf = Timeframe::DAY_1;
        let key = key(&symbol, tf);
        let (_, fresh) = fetch(&symbol, tf, 3, LONG, |_| Ok(series(1..4))).unwrap();
        assert_eq!(fresh, Duration::ZERO);
        let old = Duration::from_secs(90);
        held()
            .lock()
            .unwrap()
            .entries
            .get_mut(&key)
            .unwrap()
            .fetched -= old;
        let (prices, age) = fetch(&symbol, tf, 3, LONG, |_| panic!("cached")).unwrap();
        forget_where(|entry| entry == key);
        let (_, new_age) = fetch(&symbol, tf, 3, LONG, |_| Ok(series(5..8))).unwrap();
        assert_eq!(new_age, Duration::ZERO);
        assert_eq!(prices, series(1..4));
        assert!(age >= old);
    }

    #[test]
    fn the_joined_reader_gets_the_same_answer_even_when_no_idle_bars_fit() {
        let pool = Budget::new(0);
        let mut state = Held::default();
        let first = state.join(&pool, "price");
        let second = state.join(&pool, "price");
        {
            let mut turn = first.turn.lock().unwrap();
            state.publish("price", &first, &mut turn, 12, series(10..22));
        }
        drop(first);
        pool.trim();
        {
            let _turn = second.turn.lock().unwrap();
            let answer = state.entries["price"].candles.get().expect("shared flight");
            assert_eq!(*answer, series(10..22));
        }
        drop(second);
        assert_eq!(pool.bytes(), 0);
        assert!(state.entries["price"].candles.get().is_none());
    }
}
