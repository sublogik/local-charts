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

pub(super) fn anchors(source: DataSource, ticker: &str, day: i64) -> Option<Performance> {
    lock(&LEVELS)
        .get(&(source, ticker.to_owned()))
        .filter(|entry| entry.saved.levels.day == day)
        .map(|entry| entry.anchors)
}

/// Read only. Painting and sorting never contact the provider.
pub fn cached(source: DataSource, ticker: &str) -> Option<Snapshot> {
    let key = (source, ticker.to_owned());
    if let Some(v) = lock(&LEVELS).get(&key) {
        return Some(v.saved);
    }
    let now = crate::clock::now_ms();
    let entry = load_from_disk(source, ticker, now)?;
    let saved = entry.saved;
    let mut cache = lock(&LEVELS);
    if cache.len() < 256 {
        cache.entry(key).or_insert(entry);
    }
    Some(saved)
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

fn reusable(saved: Snapshot, now: i64, known: Option<MovingAverages>) -> Option<Snapshot> {
    if !(0..DAY).contains(&(now - saved.fetched_ms)) {
        return None;
    }
    if let Some(today) = known {
        return saved
            .levels
            .marked(today.day, today.close)
            .map(|levels| Snapshot {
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

/// A historical range always supplies an explicit end. Gateway's "latest"
/// form would create a subscription, even for a single read.
pub fn obtain(
    source: DataSource,
    ticker: &str,
    now: i64,
    known: Option<MovingAverages>,
) -> Result<MovingAverages, ProviderError> {
    obtain_with(source, ticker, now, known, false, || {
        history(source, ticker, now, 18)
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
        // A different trading day or a shorter response cannot replace
        // better data that already made it into the table. When 18y history and the 425d sample
        // disagree by today's forming bar, fall back to `raw` as long as it reaches the last
        // closed trading day rather than failing the row as NoData.
        if let Some(mut same) = raw.marked(today.day, today.close) {
            for (dest, recent) in same.levels.iter_mut().zip(today.levels) {
                if recent.is_some() {
                    *dest = recent;
                }
            }
            same
        } else if raw.day >= last_closed_day(now) {
            raw
        } else {
            return Err(missing());
        }
    } else {
        raw
    };
    let mut cache = lock(&LEVELS);
    if cache.len() >= 256
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, v)| v.saved.fetched_ms)
            .map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    let entry = Entry {
        saved: Snapshot {
            fetched_ms: now,
            levels,
        },
        anchors: Performance::from_daily(bars),
    };
    cache.insert((source, ticker.to_owned()), entry);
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
        let mut today = MovingAverages { close: 110.0, ..a };
        let fresh = reusable(saved, 4000, Some(today)).unwrap();
        assert_eq!(fresh.fetched_ms, 2000);
        assert_eq!(fresh.levels.levels[0], Some(51.0));
        assert_eq!(fresh.levels.levels[11], Some(50.1));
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
    fn save_falls_back_to_raw_when_long_history_differs_from_known_by_one_forming_bar() {
        let ticker = "TEST_SAVE_FALLBACK_ONE_BAR";
        let prev = days_from_civil(2026, 6, 16);
        let today = days_from_civil(2026, 6, 17);
        let now = session::open_ms(today) + 3_600_000;
        lock(&LEVELS).remove(&(DataSource::Yahoo, ticker.to_owned()));

        let known = MovingAverages {
            day: today,
            close: 105.0,
            levels: [Some(100.0); 12],
        };
        let saved = save(
            DataSource::Yahoo,
            ticker,
            now,
            Some(known),
            &daily_bars(prev, 100.0),
        )
        .expect("falls back to raw when raw covers last_closed_day");
        assert_eq!(saved.day, prev);
        assert_eq!(saved.close, 100.0);

        // Stale history older than last_closed_day is still rejected.
        let err = save(
            DataSource::Yahoo,
            ticker,
            now,
            Some(known),
            &daily_bars(prev - 1, 100.0),
        )
        .expect_err("stale history rejected");
        assert_eq!(err.kind, ErrorKind::NoData);

        lock(&LEVELS).remove(&(DataSource::Yahoo, ticker.to_owned()));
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
