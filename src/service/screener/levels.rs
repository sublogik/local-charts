//! Shared, bounded stock levels for the screener and the expanded watchlist.
//! Keep the averages and seven reference closes, releasing all raw history after calculation.
use super::{DAY, last_closed_day};
use crate::service::fetch_candles;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::session::{self, SessionMode};
use local_charts_market_core::screener::{MovingAverages, Performance};
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

type Key = (DataSource, String);

/// Disk namespace for compact moving-average snapshots (~180 bytes per ticker).
const DISK_NAMESPACE: &str = "screener_levels.v1";
const DISK_TTL: Duration = Duration::from_secs(7 * 86_400);

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedEntry {
    fetched_ms: i64,
    day: i64,
    close: f64,
    levels: [Option<f64>; 12],
    anchors: [Option<f64>; 7],
}

fn disk_key(source: DataSource, ticker: &str) -> String {
    format!(
        "{}:{}",
        source.watchlist_slug(),
        ticker.to_ascii_uppercase()
    )
}

fn load_from_disk(source: DataSource, ticker: &str, now: i64) -> Option<Entry> {
    let hit = crate::service::cache::lookup::shared().get::<PersistedEntry>(
        DISK_NAMESPACE,
        &disk_key(source, ticker),
        DISK_TTL,
    )?;
    let persisted = hit.value;
    if persisted.day < last_closed_day(now) || persisted.day > session::local_day(now) {
        return None;
    }
    let entry = Entry {
        saved: Snapshot {
            fetched_ms: persisted.fetched_ms,
            levels: MovingAverages {
                day: persisted.day,
                close: persisted.close,
                levels: persisted.levels,
            },
        },
        anchors: Performance::from_anchors(persisted.anchors),
    };
    Some(entry)
}

fn store_on_disk(source: DataSource, ticker: &str, entry: &Entry) {
    let persisted = PersistedEntry {
        fetched_ms: entry.saved.fetched_ms,
        day: entry.saved.levels.day,
        close: entry.saved.levels.close,
        levels: entry.saved.levels.levels,
        anchors: entry.anchors.anchors(),
    };
    crate::service::cache::lookup::shared().put(
        DISK_NAMESPACE,
        &disk_key(source, ticker),
        &persisted,
    );
}

/// How long a fetched daily-history MA snapshot is reused without contacting the provider again.
pub const TTL_MS: i64 = 60_000;
/// Minimum delay before retrying an automatic rollover refresh when the provider has not yet
/// returned the new trading day's daily bar.
pub const ROLLOVER_RETRY_MS: i64 = 5 * 60_000;

/// Cached daily/weekly/monthly moving averages together with when they were measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snapshot {
    pub fetched_ms: i64,
    pub levels: MovingAverages,
}

#[derive(Clone, Copy)]
struct Entry {
    saved: Snapshot,
    anchors: Performance,
}
static LEVELS: LazyLock<Mutex<HashMap<Key, Entry>>> = LazyLock::new(Mutex::default);

const CAPACITY: usize = 256;

/// The screener reads performance anchors after resolving the levels. Admit
/// disk hits as well as fresh results so the two stay together at capacity.
fn remember(cache: &mut HashMap<Key, Entry>, key: Key, entry: Entry) {
    if cache.len() >= CAPACITY
        && !cache.contains_key(&key)
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, v)| v.saved.fetched_ms)
            .map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(key, entry);
}

pub(super) fn anchors(source: DataSource, ticker: &str, day: i64) -> Option<Performance> {
    lock(&LEVELS)
        .get(&(source, ticker.to_owned()))
        .filter(|entry| entry.saved.levels.day == day)
        .map(|entry| entry.anchors)
}

/// Frame-safe probe for alerts and visible quote rows. Disk fallback stays on a worker.
pub fn in_memory(source: DataSource, ticker: &str) -> Option<Snapshot> {
    lock(&LEVELS)
        .get(&(source, ticker.to_owned()))
        .map(|v| v.saved)
}

/// Read only. This may consult the local history cache, never the provider.
pub fn cached(source: DataSource, ticker: &str) -> Option<Snapshot> {
    if let Some(saved) = in_memory(source, ticker) {
        return Some(saved);
    }
    let key = (source, ticker.to_owned());
    let now = crate::clock::now_ms();
    let entry = load_from_disk(source, ticker, now)?;
    let mut cache = lock(&LEVELS);
    if let Some(fresher) = cache.get(&key) {
        return Some(fresher.saved);
    }
    remember(&mut cache, key, entry);
    Some(entry.saved)
}

/// Whether `snapshot` is still within the 60-second cache window and has not crossed a trading day.
pub fn is_fresh(snapshot: Snapshot, now: i64) -> bool {
    (0..TTL_MS).contains(&(now - snapshot.fetched_ms))
        && snapshot.levels.day >= last_closed_day(now)
}

/// Whether `snapshot` predates the latest closed trading day or today's already-open regular session.
pub fn day_rolled(snapshot: Snapshot, now: i64) -> bool {
    if snapshot.levels.day < last_closed_day(now) {
        return true;
    }
    let today = session::local_day(now);
    session::is_trading_day(today) && now >= session::open_ms(today) && snapshot.levels.day < today
}

/// Whether an already-displayed sidebar MA card should automatically fetch fresh daily history.
/// Same-day regular-session prices are repriced in-place from the quote book with zero provider
/// calls; automatic historical refreshes only run after a trading-day rollover, with a 5-minute
/// retry backoff if the provider has not published the new day's bar yet.
pub fn needs_sidebar_refresh(snapshot: Snapshot, now: i64) -> bool {
    day_rolled(snapshot, now)
        && (now - snapshot.fetched_ms >= ROLLOVER_RETRY_MS || now < snapshot.fetched_ms)
}

/// The short response is authoritative wherever it can form a complete level.
/// A same-day correction can change more than today's closing price. Never let
/// an older cached daily level overwrite the one that passed the scan filter.
fn aligned(raw: MovingAverages, recent: MovingAverages) -> Option<MovingAverages> {
    let mut marked = raw.marked(recent.day, recent.close)?;
    for (dest, fresh) in marked.levels.iter_mut().zip(recent.levels) {
        *dest = fresh.or(*dest);
    }
    Some(marked)
}

fn reusable(saved: Snapshot, now: i64, known: Option<MovingAverages>) -> Option<Snapshot> {
    if !(0..DAY).contains(&(now - saved.fetched_ms)) {
        return None;
    }
    if let Some(today) = known {
        return aligned(saved.levels, today).map(|levels| Snapshot {
            fetched_ms: saved.fetched_ms,
            levels,
        });
    }
    is_fresh(saved, now).then_some(saved)
}

fn obtain_with(
    source: DataSource,
    ticker: &str,
    now: i64,
    known: Option<MovingAverages>,
    force: bool,
    fetch: impl FnOnce() -> Result<Vec<Kline>, ProviderError>,
) -> Result<Snapshot, ProviderError> {
    if !force
        && let Some(saved) = cached(source, ticker)
        && let Some(held) = reusable(saved, now, known)
    {
        return Ok(held);
    }
    let bars = fetch()?;
    let levels = save(source, ticker, now, known, &bars)?;
    Ok(Snapshot {
        fetched_ms: now,
        levels,
    })
}

/// A longer broker request may lag the shorter sample by today's forming bar
/// or already include a newer one. Use exactly the rows that set the screen price.
pub(super) fn merge_sample(mut history: Vec<Kline>, recent: &[Kline]) -> Vec<Kline> {
    if let Some(first) = recent.first() {
        let first_day = session::bar_day(first.open_time);
        let at = history.partition_point(|bar| session::bar_day(bar.open_time) < first_day);
        history.truncate(at);
        history.extend_from_slice(recent);
    }
    history
}

/// A historical range always supplies an explicit end. Gateway's "latest"
/// form would create a subscription, even for a single read.
pub fn obtain(
    source: DataSource,
    ticker: &str,
    now: i64,
    known: Option<MovingAverages>,
    recent: &[Kline],
) -> Result<MovingAverages, ProviderError> {
    obtain_with(source, ticker, now, known, false, || {
        Ok(merge_sample(history(source, ticker, now, 18)?, recent))
    })
    .map(|snapshot| snapshot.levels)
}

/// Fetches levels with their measurement timestamp, reusing a fresh cache entry when available.
pub fn fetch(source: DataSource, ticker: &str, now: i64) -> Result<Snapshot, ProviderError> {
    obtain_with(source, ticker, now, None, false, || {
        history(source, ticker, now, 18)
    })
}

/// Deliberate refresh: bypasses the 60-second cache and fetches fresh daily history.
pub fn refresh(source: DataSource, ticker: &str, now: i64) -> Result<Snapshot, ProviderError> {
    obtain_with(source, ticker, now, None, true, || {
        history(source, ticker, now, 18)
    })
}

pub(super) fn history(
    source: DataSource,
    ticker: &str,
    now: i64,
    years: i64,
) -> Result<Vec<Kline>, ProviderError> {
    let market = VenueSymbol::new(source, ticker).in_session(SessionMode::Regular);
    let request = CandleRequest::between(
        &market,
        Timeframe::DAY_1,
        now - years * 366 * DAY,
        now + 1,
        if years == 18 { 4600 } else { 6400 },
    );
    fetch_candles(&request)
}
pub(super) fn save(
    source: DataSource,
    ticker: &str,
    now: i64,
    known: Option<MovingAverages>,
    bars: &[Kline],
) -> Result<MovingAverages, ProviderError> {
    let missing = || ProviderError::new(source, ErrorKind::NoData);
    let raw = MovingAverages::from_daily(bars).ok_or_else(missing)?;
    if raw.day < last_closed_day(now) || raw.day > session::local_day(now) {
        return Err(missing());
    }
    let levels = if let Some(today) = known {
        // Never combine a yesterday close with a different quote in the
        // same result row, even if a provider omits the forming session.
        aligned(raw, today).ok_or_else(missing)?
    } else {
        raw
    };
    let mut cache = lock(&LEVELS);
    let key = (source, ticker.to_owned());
    if cache
        .get(&key)
        .is_some_and(|entry| entry.saved.fetched_ms > now)
    {
        // An earlier scan finished after a newer sidebar refresh.
        return Ok(levels);
    }
    let entry = Entry {
        saved: Snapshot {
            fetched_ms: now,
            levels,
        },
        anchors: Performance::from_daily(bars),
    };
    remember(&mut cache, key, entry);
    drop(cache);
    store_on_disk(source, ticker, &entry);
    Ok(levels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::calendar::days_from_civil;

    fn daily_bars(end_day: i64, close: f64) -> Vec<Kline> {
        ((end_day - 19)..=end_day)
            .map(|day| Kline {
                open_time: day * DAY,
                close_time: (day + 1) * DAY - 1,
                open: close,
                high: close,
                low: close,
                close,
                volume: 100_000.0,
            })
            .collect()
    }

    #[test]
    fn same_day_snapshots_can_reprice_all_levels_but_never_cross_dates() {
        let a = MovingAverages {
            day: 7,
            close: 90.0,
            levels: [Some(50.0); 12],
        };
        let saved = Snapshot {
            fetched_ms: 2000,
            levels: a,
        };
        let mut today = MovingAverages {
            close: 110.0,
            levels: [None; 12],
            ..a
        };
        let fresh = reusable(saved, 4000, Some(today)).unwrap();
        assert_eq!(fresh.fetched_ms, 2000);
        assert_eq!(fresh.levels.levels[0], Some(51.0));
        assert_eq!(fresh.levels.levels[11], Some(50.1));
        today.levels[0] = Some(52.25);
        let corrected = reusable(saved, 4000, Some(today)).unwrap();
        assert_eq!(corrected.levels.levels[0], Some(52.25));
        assert_eq!(corrected.levels.levels[11], Some(50.1));
        assert_eq!(reusable(saved, DAY + 2000, Some(today)), None);
        today.day = 8;
        assert_eq!(reusable(saved, 4000, Some(today)), None);
    }

    #[test]
    fn deliberate_refresh_bypasses_the_sixty_second_cache() {
        let ticker = "TEST_REFRESH_BYPASS_60S";
        let day = days_from_civil(2026, 6, 17);
        let now = session::open_ms(day) + 3_600_000;
        lock(&LEVELS).remove(&(DataSource::Yahoo, ticker.to_owned()));

        let mut calls = 0;
        let first = obtain_with(DataSource::Yahoo, ticker, now, None, false, || {
            calls += 1;
            Ok(daily_bars(day, 100.0))
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(first.fetched_ms, now);
        assert_eq!(first.levels.close, 100.0);

        // Within 60s, a regular read reuses the cached snapshot without contacting the provider.
        let cached_hit = obtain_with(DataSource::Yahoo, ticker, now + 10_000, None, false, || {
            calls += 1;
            Ok(daily_bars(day, 105.0))
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(cached_hit, first);

        // Deliberate refresh bypasses the 60s cache and records the new measurement time and price.
        let refreshed = obtain_with(DataSource::Yahoo, ticker, now + 10_000, None, true, || {
            calls += 1;
            Ok(daily_bars(day, 105.0))
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(refreshed.fetched_ms, now + 10_000);
        assert_eq!(refreshed.levels.close, 105.0);
        assert_eq!(cached(DataSource::Yahoo, ticker), Some(refreshed));

        // Once 60s pass, even a non-forced fetch refreshes automatically.
        let expired = obtain_with(
            DataSource::Yahoo,
            ticker,
            now + 10_000 + TTL_MS,
            None,
            false,
            || {
                calls += 1;
                Ok(daily_bars(day, 108.0))
            },
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(expired.fetched_ms, now + 10_000 + TTL_MS);
        assert_eq!(expired.levels.close, 108.0);

        lock(&LEVELS).remove(&(DataSource::Yahoo, ticker.to_owned()));
    }

    #[test]
    fn sidebar_auto_refresh_only_runs_after_day_rollover_with_backoff() {
        let wed = days_from_civil(2026, 6, 17);
        let thu = wed + 1;
        let sat = days_from_civil(2026, 6, 20);
        let wed_open = session::open_ms(wed);
        let wed_close = session::close_ms(wed);
        let thu_premarket = session::local_instant(thu, session::PRE_MARKET_MS);
        let thu_open = session::open_ms(thu);

        let same_day = Snapshot {
            fetched_ms: wed_open + 60_000,
            levels: MovingAverages {
                day: wed,
                close: 100.0,
                levels: [Some(90.0); 12],
            },
        };

        // Same-day snapshot never polls again even hours later or after close.
        assert!(!day_rolled(same_day, wed_open + 2 * 3_600_000));
        assert!(!needs_sidebar_refresh(same_day, wed_open + 2 * 3_600_000));
        assert!(!needs_sidebar_refresh(same_day, wed_close + 30 * 60_000));

        // Overnight / premarket before 09:30 ET still keeps yesterday's close without polling.
        assert!(!day_rolled(same_day, thu_premarket));
        assert!(!needs_sidebar_refresh(same_day, thu_premarket));
        assert!(!needs_sidebar_refresh(same_day, thu_open - 1));

        // Once Thursday's regular session opens, rollover triggers one automatic refresh.
        assert!(day_rolled(same_day, thu_open));
        assert!(needs_sidebar_refresh(same_day, thu_open));

        // If the provider still returns Wednesday's bar on that refetch, back off for 5 minutes.
        let stale_retry = Snapshot {
            fetched_ms: thu_open,
            levels: same_day.levels,
        };
        assert!(day_rolled(stale_retry, thu_open + ROLLOVER_RETRY_MS - 1));
        assert!(!needs_sidebar_refresh(
            stale_retry,
            thu_open + ROLLOVER_RETRY_MS - 1
        ));
        assert!(needs_sidebar_refresh(
            stale_retry,
            thu_open + ROLLOVER_RETRY_MS
        ));

        // Weekend with Friday's close does not roll or poll.
        let fri = days_from_civil(2026, 6, 19);
        let fri_snap = Snapshot {
            fetched_ms: session::close_ms(fri),
            levels: MovingAverages {
                day: fri,
                close: 100.0,
                levels: [Some(90.0); 12],
            },
        };
        assert!(!day_rolled(fri_snap, session::open_ms(sat)));
        assert!(!needs_sidebar_refresh(fri_snap, session::open_ms(sat)));
    }

    #[test]
    fn long_history_uses_the_same_forming_session_as_the_table_and_cache() {
        let source = DataSource::Yahoo;
        let ticker = "TEST_SAVE_FALLBACK_ONE_BAR";
        let today = days_from_civil(2026, 6, 17);
        let now = session::open_ms(today) + 3_600_000;
        let older = daily_bars(today - 1, 100.0);
        let recent = daily_bars(today, 105.0);
        let today_only = &recent[recent.len() - 1..];
        let known = MovingAverages::from_daily(today_only).unwrap();
        let full = merge_sample(older.clone(), today_only);
        let saved = save(source, ticker, now, Some(known), &full).unwrap();
        assert_eq!(saved.day, today);
        assert_eq!(saved.close, 105.0);
        assert_eq!(saved.levels[0], Some(100.25));
        assert!(saved.distance(0).unwrap().percent > 4.0);
        assert_eq!(in_memory(source, ticker).unwrap().levels, saved);
        assert_eq!(
            save(source, ticker, now, Some(known), &older)
                .unwrap_err()
                .kind,
            ErrorKind::NoData
        );
        // The reverse order also keeps a coherent older row.
        let aligned = merge_sample(full, &older);
        assert_eq!(aligned.last().unwrap().close, 100.0);
        assert_eq!(aligned.len(), older.len());
        let prior = save(source, ticker, now - 1, None, &aligned).unwrap();
        assert_eq!(prior.day, today - 1);
        assert_eq!(in_memory(source, ticker).unwrap().levels, saved);
        lock(&LEVELS).remove(&(source, ticker.to_owned()));
    }

    #[test]
    fn a_full_cache_keeps_reloaded_levels_together_with_their_performance_anchors() {
        let mut cache = HashMap::new();
        let key = |i: usize| (DataSource::Yahoo, format!("S{i}"));
        let item = |stamp: i64| Entry {
            saved: Snapshot {
                fetched_ms: stamp,
                levels: MovingAverages {
                    day: 10,
                    close: 42.,
                    levels: [Some(40.); 12],
                },
            },
            anchors: Performance::from_anchors([Some(stamp as f64); 7]),
        };
        for i in 0..CAPACITY {
            remember(&mut cache, key(i), item(i as i64 + 10));
        }
        // A disk hit can be older than every resident item. It still has to
        // reach the table with its 3Y/5Y reference closes.
        remember(&mut cache, key(CAPACITY), item(5));
        assert_eq!(cache.len(), CAPACITY);
        assert!(!cache.contains_key(&key(0)));
        let recent = cache[&key(CAPACITY)];
        assert_eq!(recent.saved.levels.close, 42.);
        assert_eq!(recent.anchors.anchors()[6], Some(5.));
        remember(&mut cache, key(CAPACITY), item(500));
        assert_eq!(cache.len(), CAPACITY);
        assert_eq!(cache[&key(CAPACITY)].anchors.anchors()[6], Some(500.));
    }

    #[test]
    fn persisted_entry_rejects_stale_and_future_days() {
        let day = days_from_civil(2026, 6, 17);
        let now = session::open_ms(day) + 3_600_000;
        let fresh = PersistedEntry {
            fetched_ms: now,
            day,
            close: 100.0,
            levels: [Some(99.0); 12],
            anchors: [None; 7],
        };
        let raw = serde_json::to_string(&fresh).unwrap();
        let decoded: PersistedEntry = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded.day, day);
        assert_eq!(decoded.close, 100.0);
        assert_eq!(decoded.levels[0], Some(99.0));
        assert!(decoded.day >= last_closed_day(now) && decoded.day <= session::local_day(now));
        let stale_day = last_closed_day(now) - 1;
        assert!(stale_day < last_closed_day(now));
    }
}
