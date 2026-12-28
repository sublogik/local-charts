//! Share daily pages and history-only continuous futures between the chart,
//! scripts and screener. Every page is private to a connected Gateway. A newer
//! connection gets new slots even if the previous socket is still answering.
use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Error};
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Timeframe};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const CAP: usize = 128;
const FRESH: Duration = Duration::from_secs(30);
const PAST: Duration = Duration::from_secs(180);

type Key = (String, Timeframe, BarFeed, End);
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum End {
    Recent(i64),
    Before(i64),
}
struct Page {
    arrived: Instant,
    count: usize,
    rows: Result<Vec<Bar>, Error>,
}
struct Slot {
    opened: Instant,
    // A request that is waiting for the broker's pacing window can still
    // grow to serve a longer study. Never hold the slots map while waiting.
    wanted: AtomicUsize,
    answer: Mutex<Option<Page>>,
}
impl Default for Slot {
    fn default() -> Self {
        Self {
            opened: Instant::now(),
            wanted: AtomicUsize::new(0),
            answer: Mutex::default(),
        }
    }
}

#[derive(Default)]
pub(super) struct Pages {
    slots: Mutex<HashMap<Key, (Instant, Arc<Slot>)>>,
}
impl Pages {
    pub(super) fn expire(&self, ticker: &str, length: Timeframe, since: Instant) {
        lock(&self.slots).retain(|(id, frame, ..), (_, slot)| {
            id != ticker || *frame != length || slot.opened >= since
        });
    }

    pub(super) fn clear(&self) {
        lock(&self.slots).clear();
    }

    pub(super) fn load(
        &self,
        request: &BarsRequest<'_>,
        now: i64,
        reserve: impl FnOnce() -> Result<(), Error>,
        fetch: impl FnOnce(usize) -> Result<Vec<Bar>, Error>,
    ) -> Result<Vec<Bar>, Error> {
        self.load_covering(request, now, reserve, |_| false, fetch)
    }

    /// A continuous reader estimates a wider window to reach a date in
    /// the past. If the cache already holds enough *traded* bars at that
    /// date, a weekend or other gap must not trigger a second wire read.
    pub(super) fn load_covering(
        &self,
        request: &BarsRequest<'_>,
        now: i64,
        reserve: impl FnOnce() -> Result<(), Error>,
        covers: impl FnOnce(&[Bar]) -> bool,
        fetch: impl FnOnce(usize) -> Result<Vec<Bar>, Error>,
    ) -> Result<Vec<Bar>, Error> {
        let BarsRequest {
            ticker,
            count,
            before_ms,
            length,
            feed,
        } = *request;
        let end = before_ms.unwrap_or_else(|| now.saturating_add(1));
        let grid = DataSource::Ibkr.market_grid(ticker);
        // Exact historical boundaries keep replay independent of live data.
        let current = end >= now.saturating_sub(1_000);
        let key = (
            ticker.to_owned(),
            length,
            feed,
            if current {
                // Expire the previous page at the instrument's actual
                // rollover. A Globex trading day can change before UTC midnight.
                End::Recent(grid.bucket_start_ms(length, now))
            } else {
                End::Before(end)
            },
        );
        let ttl = if current || end > now.saturating_sub(DAY) {
            FRESH
        } else {
            PAST
        };
        let slot = {
            let mut map = lock(&self.slots);
            if !map.contains_key(&key)
                && map.len() >= CAP
                && let Some(old) = map
                    .iter()
                    .filter(|(_, (_, s))| Arc::strong_count(s) == 1)
                    .min_by_key(|(_, v)| v.0)
                    .map(|(k, _)| k.clone())
            {
                map.remove(&old);
            }
            let item = map
                .entry(key)
                .or_insert_with(|| (Instant::now(), Arc::default()));
            item.0 = Instant::now();
            Arc::clone(&item.1)
        };
        // Hold only the lock for this symbol and end. The connection lock can
        // invalidate the entire map while a worker is still on the wire.
        // A caller requesting more than the per-page memory limit needs its
        // own response. Promoting another read to it would only duplicate it.
        const MAX_STORED: usize = 8_192;
        if count <= MAX_STORED {
            slot.wanted.fetch_max(count, Ordering::Relaxed);
        }
        let mut answer = lock(&slot.answer);
        if let Some(page) = answer.as_ref() {
            let elapsed = page.arrived.elapsed();
            match &page.rows {
                Ok(bars)
                    if elapsed < ttl
                        && (page.count >= count || bars.len() >= count || covers(bars)) =>
                {
                    // A hit never leaves a large speculative request behind.
                    let _ = slot.wanted.compare_exchange(
                        count,
                        0,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    );
                    let len = bars
                        .partition_point(|b| b.stamp.open_ms(grid).is_some_and(|open| open < end));
                    return Ok(bars[len.saturating_sub(count)..len].to_vec());
                }
                Err(reason) if elapsed < Duration::from_secs(3) => return Err(reason.clone()),
                _ => {}
            }
        }
        let mut requested = count;
        let mut rows = reserve().and_then(|()| {
            // Decide the duration only once IBKR is ready. If a new, longer
            // reader arrives later, it checks the actual coverage when we finish.
            requested = slot.wanted.swap(0, Ordering::Relaxed).max(count);
            fetch(requested)
        });
        // Preserve order and place a ceiling on retained memory. Larger windows
        // are still returned intact to the caller. Empty answers can be shared.
        if rows.as_ref().map_or(true, |r| {
            r.len() <= MAX_STORED
                && r.iter().all(|b| b.stamp.open_ms(grid).is_some())
                && r.windows(2)
                    .all(|p| p[0].stamp.open_ms(grid) < p[1].stamp.open_ms(grid))
        }) {
            *answer = Some(Page {
                arrived: Instant::now(),
                count: requested,
                rows: rows.clone(),
            });
        }
        // A wider answer belongs to the cache. Each reader gets only its
        // own trailing window, with the same boundary on hits and misses.
        if let Ok(bars) = &mut rows {
            bars.retain(|bar| bar.stamp.open_ms(grid).is_some_and(|open| open < end));
            bars.drain(..bars.len().saturating_sub(count));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market::ports::gateway::Stamp;

    impl Pages {
        fn read(
            &self,
            ticker: &str,
            end: i64,
            count: usize,
            now: i64,
            fetch: impl FnOnce() -> Result<Vec<Bar>, Error>,
        ) -> Result<Vec<Bar>, Error> {
            self.load(
                &BarsRequest {
                    ticker,
                    feed: BarFeed::Regular,
                    length: Timeframe::DAY_1,
                    before_ms: Some(end),
                    count,
                },
                now,
                || Ok(()),
                |_| fetch(),
            )
        }
    }
    fn series() -> Vec<Bar> {
        (1..=200)
            .map(|i| Bar {
                stamp: Stamp::Day(i),
                open: i as f64,
                high: i as f64,
                low: i as f64,
                close: i as f64,
                volume: Some(1.),
            })
            .collect()
    }
    #[test]
    fn concurrent_daily_reads_share_coverage_and_respect_symbol_date_and_reconnect() {
        let pages = Pages::default();
        let n = std::sync::atomic::AtomicUsize::default();
        let end = DAY * 201;
        let read = || {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(series())
        };
        std::thread::scope(|scope| {
            for _ in 0..12 {
                scope.spawn(|| {
                    assert_eq!(pages.read("AAA", end, 200, end, read).unwrap().len(), 200)
                });
            }
        });
        assert_eq!(
            pages.read("AAA", end + 30, 10, end + 29, read).unwrap()[0].close,
            191.
        );
        assert_eq!(n.load(std::sync::atomic::Ordering::Relaxed), 1);
        pages.read("AAA", end - 2 * DAY, 10, end, read).unwrap();
        pages.read("BBB", end, 10, end, read).unwrap();
        pages.clear();
        pages.read("AAA", end, 200, end, read).unwrap();
        assert_eq!(n.load(std::sync::atomic::Ordering::Relaxed), 4);
    }
    #[test]
    fn futures_rollover_rekeys_the_live_page_in_the_same_utc_day() {
        use local_charts_market_core::market::session::forex;
        let root = "MES@CME.USD.CONTFUT.711280073";
        // Midweek in winter, the next trading date starts before UTC midnight.
        let rollover = forex::day_open_ms(20_811);
        let pages = Pages::default();
        assert_eq!(rollover.div_euclid(DAY), (rollover - 1).div_euclid(DAY));
        pages
            .read(root, rollover - 1, 3, rollover - 1, || Ok(vec![]))
            .unwrap();
        let actual = pages
            .read(root, rollover + 1, 3, rollover, || Ok(series()))
            .unwrap();
        assert_eq!(actual, series()[197..]);
    }

    #[test]
    fn a_long_study_joins_a_short_read_before_its_pacing_turn() {
        let pages = Pages::default();
        let end = DAY * 201;
        let short = BarsRequest {
            ticker: "ABC",
            feed: BarFeed::Regular,
            length: Timeframe::DAY_1,
            before_ms: Some(end),
            count: 20,
        };
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                pages
                    .load(
                        &short,
                        end,
                        || {
                            gate.wait();
                            crate::service::work_queue::wait_until(
                                "long study never joined",
                                || {
                                    lock(&pages.slots)
                                        .values()
                                        .any(|(_, s)| s.wanted.load(Ordering::Relaxed) == 180)
                                },
                            );
                            Ok(())
                        },
                        |count| {
                            assert_eq!(count, 180);
                            Ok(series())
                        },
                    )
                    .unwrap()
            });
            gate.wait();
            let covered = pages
                .load(
                    &BarsRequest {
                        count: 180,
                        ..short
                    },
                    end,
                    || panic!("second pacing slot"),
                    |_| panic!("second history read"),
                )
                .unwrap();
            assert_eq!(covered, series()[20..]);
            let tail = first.join().unwrap();
            assert_eq!(tail.len(), 20);
            assert_eq!(tail, covered[160..]);
        });
    }

    #[test]
    fn refused_siblings_do_not_retry_or_hide_errors() {
        let p = Pages::default();
        assert_eq!(
            p.read("XYZ", 12, 30, 12, || Err(Error::TimedOut)),
            Err(Error::TimedOut)
        );
        assert_eq!(
            p.read("XYZ", 12, 100, 12, || panic!("duplicate request")),
            Err(Error::TimedOut)
        );
    }
}
