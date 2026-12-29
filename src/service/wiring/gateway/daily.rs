//! Share daily pages and history-only continuous futures between the chart,
//! scripts and screener. Every page is private to a connected Gateway. A newer
//! connection gets new slots even if the previous socket is still answering.
use crate::service::work_queue::{self, Urgency};
use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Error};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{DataSource, Timeframe};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const CAP: usize = 128;
/// The longest page that is kept.
pub(super) const MAX_STORED: usize = 8_192;
/// The most bars all pages hold together: 16 MB at 64 bytes a bar.
const MAX_BARS: usize = 32 * MAX_STORED;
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
    /// The most urgent of those who wait for it, whoever asked first.
    urgency: AtomicU8,
    /// How many bars `answer` holds.
    held: AtomicUsize,
    answer: Mutex<Option<Page>>,
}

impl Slot {
    fn urgency(&self) -> Urgency {
        const ORDER: [Urgency; 4] = [
            Urgency::Shown,
            Urgency::Study,
            Urgency::Older,
            Urgency::Background,
        ];
        ORDER[usize::from(self.urgency.load(Ordering::Relaxed)).min(3)]
    }
}

impl Page {
    /// Whether the market has no bars before the first: far fewer came than were asked for. A few
    /// less can be the holidays of an exchange that shuts more often than New York's.
    fn reaches_the_start(&self, bars: &[Bar]) -> bool {
        bars.len() + self.count / 10 < self.count
    }
}

/// How many of the newest days hold the `count` before `before_ms`, when one read ending now can
/// serve them: a chart's older days are then the ones its studies read anyway. `None` for a moment
/// inside a session, whose own day must stop there, and for one so long ago that the read would be
/// mostly days nobody asked for. A day of all hours goes on after the session's close: only the UTC
/// midnight a chart pages back from is known to come after one such day and before the next.
pub(super) fn count_from_now(
    grid: Grid,
    feed: BarFeed,
    before_ms: i64,
    count: usize,
    now: i64,
) -> Option<usize> {
    if before_ms >= now.saturating_sub(1_000)
        || (grid == Grid::UsEquities && feed == BarFeed::Extended && before_ms % DAY != 0)
    {
        return None;
    }
    let last = grid.bucket_start_ms(Timeframe::DAY_1, before_ms - 1);
    if grid.session_end_ms(Timeframe::DAY_1, last) > before_ms {
        return None;
    }
    let days = (now - before_ms) / DAY;
    let since = usize::try_from(if grid == Grid::UsEquities {
        (days / 7 + 1) * 5 + 2
    } else {
        days + 2
    })
    .ok()?;
    (since <= count && since + count <= MAX_STORED).then_some(since + count)
}
impl Default for Slot {
    fn default() -> Self {
        Self {
            opened: Instant::now(),
            wanted: AtomicUsize::new(0),
            urgency: AtomicU8::new(u8::MAX),
            held: AtomicUsize::new(0),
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

    /// Forgets the pages read longest ago until the rest fit in [`MAX_BARS`].
    fn bound(&self, kept: &Arc<Slot>) {
        let mut map = lock(&self.slots);
        let held = |slot: &Slot| slot.held.load(Ordering::Relaxed);
        let mut total: usize = map.values().map(|(_, slot)| held(slot)).sum();
        while total > MAX_BARS
            && let Some(oldest) = map
                .iter()
                .filter(|(_, (_, slot))| held(slot) > 0 && !Arc::ptr_eq(slot, kept))
                .min_by_key(|(_, (used, _))| *used)
                .map(|(key, _)| key.clone())
        {
            total -= map.remove(&oldest).map_or(0, |(_, slot)| held(&slot));
        }
    }

    /// `reserve` waits for the request's turn, as urgent as its argument says at the time, and
    /// `fetch` makes it.
    ///
    /// A continuous reader estimates a wider window to reach a date in
    /// the past. If the cache already holds enough *traded* bars at that
    /// date, a weekend or other gap must not trigger a second wire read.
    pub(super) fn load<T>(
        &self,
        request: &BarsRequest<'_>,
        now: i64,
        reserve: impl FnOnce(&dyn Fn() -> Urgency) -> Result<T, Error>,
        covers: impl FnOnce(&[Bar]) -> bool,
        fetch: impl FnOnce(usize, T) -> Result<Vec<Bar>, Error>,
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
        if count <= MAX_STORED {
            slot.wanted.fetch_max(count, Ordering::Relaxed);
        }
        slot.urgency
            .fetch_min(work_queue::urgency() as u8, Ordering::Relaxed);
        let mut answer = lock(&slot.answer);
        // Again, as the read just waited for forgot it.
        slot.urgency
            .fetch_min(work_queue::urgency() as u8, Ordering::Relaxed);
        if let Some(page) = answer.as_ref() {
            let elapsed = page.arrived.elapsed();
            match &page.rows {
                Ok(bars)
                    if elapsed < ttl
                        && (page.count >= count
                            || bars.len() >= count
                            || (length == Timeframe::DAY_1 && page.reaches_the_start(bars))
                            || covers(bars)) =>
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
        let mut rows = reserve(&|| slot.urgency()).and_then(|turn| {
            // Decide the duration only once IBKR is ready. If a new, longer
            // reader arrives later, it checks the actual coverage when we finish.
            requested = slot.wanted.swap(0, Ordering::Relaxed).max(count);
            fetch(requested, turn)
        });
        slot.urgency.store(u8::MAX, Ordering::Relaxed);
        // Preserve order and place a ceiling on retained memory. Larger windows
        // are still returned intact to the caller. Empty answers can be shared.
        if rows.as_ref().map_or(true, |r| {
            r.len() <= MAX_STORED
                && r.iter().all(|b| b.stamp.open_ms(grid).is_some())
                && r.windows(2)
                    .all(|p| p[0].stamp.open_ms(grid) < p[1].stamp.open_ms(grid))
        }) {
            slot.held
                .store(rows.as_ref().map_or(0, Vec::len), Ordering::Relaxed);
            *answer = Some(Page {
                arrived: Instant::now(),
                count: requested,
                rows: rows.clone(),
            });
            drop(answer);
            self.bound(&slot);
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
                |_| Ok(()),
                |_| false,
                |_, ()| fetch(),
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
                        |_| {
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
                        |_| false,
                        |count, ()| {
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
                    |_| -> Result<(), Error> { panic!("second pacing slot") },
                    |_| false,
                    |_, ()| panic!("second history read"),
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

    /// Days of a market from 1970 day `first` up to and with `last`.
    fn days(first: i64, last: i64) -> Vec<Bar> {
        (first..=last)
            .map(|day| Bar {
                stamp: Stamp::Day(day),
                close: day as f64,
                ..series()[0]
            })
            .collect()
    }

    #[test]
    fn all_pages_together_stay_within_the_memory_bound_and_the_last_read_stay() {
        let pages = Pages::default();
        let last = 20_000;
        let end = DAY * (last + 1);
        let count = MAX_STORED;
        let read = |ticker: &str| {
            pages
                .read(ticker, end, count, end, || {
                    Ok(days(last + 1 - count as i64, last))
                })
                .unwrap()
        };
        for n in 0..40 {
            assert_eq!(read(&format!("S{n}")).len(), count);
            read("S0");
        }
        let held: usize = lock(&pages.slots)
            .values()
            .map(|(_, slot)| {
                lock(&slot.answer)
                    .as_ref()
                    .unwrap()
                    .rows
                    .as_ref()
                    .unwrap()
                    .len()
            })
            .sum();
        assert_eq!(held, MAX_BARS);
        assert_eq!(size_of::<Bar>(), 64);
        let refetched = |ticker: &str| {
            let mut asked = false;
            pages
                .read(ticker, end, 5, end, || {
                    asked = true;
                    Ok(days(last - 4, last))
                })
                .unwrap();
            asked
        };
        assert!(!refetched("S0") && !refetched("S39"));
        assert!(refetched("S1"));
    }

    #[test]
    fn a_young_market_is_not_asked_for_the_years_before_it_was_listed_again() {
        let pages = Pages::default();
        let end = DAY * 20_001;
        let listed = || Ok(days(19_801, 20_000));
        assert_eq!(
            pages.read("NEW", end, 1_000, end, listed).unwrap().len(),
            200
        );
        let more = pages
            .read("NEW", end, 5_000, end, || panic!("asked again"))
            .unwrap();
        assert_eq!(more.len(), 200);
        // One that is a few days short may only shut more often than New York.
        assert_eq!(pages.read("KRX", end, 205, end, listed).unwrap().len(), 200);
        let mut asked = false;
        pages
            .read("KRX", end, 400, end, || {
                asked = true;
                Ok(days(19_601, 20_000))
            })
            .unwrap();
        assert!(asked);
    }

    #[test]
    fn older_days_come_from_todays_read_unless_the_moment_cuts_a_session() {
        use local_charts_market_core::market::session;
        let grid = Grid::UsEquities;
        let wednesday = 20_803;
        let now = session::open_ms(wednesday) + 3_600_000;
        let of = |feed, before| count_from_now(grid, feed, before, 1_000, now);
        let count = |before| of(BarFeed::Regular, before);
        // A chart asks for what is before its oldest day.
        let hundred_days_ago = (wednesday - 100) * DAY;
        let total = count(hundred_days_ago).unwrap();
        assert!((1_070..1_085).contains(&total), "{total}");
        assert!(count(session::close_ms(wednesday - 1)).is_some());
        // A replay cut inside yesterday's session must not see how it ended.
        assert_eq!(count(session::close_ms(wednesday - 1) - 1), None);
        assert_eq!(count(session::open_ms(wednesday - 1) + 1), None);
        assert_eq!(count(now), None, "that is today's read itself");
        assert_eq!(count((wednesday - 4_000) * DAY), None);
        let deep = count_from_now(grid, BarFeed::Regular, hundred_days_ago, 8_150, now);
        assert_eq!(deep, None);
        // A day of all hours still trades after the bell.
        let bell = session::close_ms(wednesday - 1);
        assert_eq!(of(BarFeed::Extended, bell), None);
        assert_eq!(of(BarFeed::Extended, hundred_days_ago), Some(total));
    }

    #[test]
    fn a_page_first_asked_for_the_backfill_is_as_urgent_as_the_study_that_joins_it() {
        let pages = Pages::default();
        let end = DAY * 201;
        let request = BarsRequest {
            ticker: "ABC",
            feed: BarFeed::Regular,
            length: Timeframe::DAY_1,
            before_ms: Some(end),
            count: 20,
        };
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                work_queue::with_urgency(Urgency::Older, || {
                    pages.load(
                        &request,
                        end,
                        |urgency| {
                            assert_eq!(urgency(), Urgency::Older);
                            gate.wait();
                            work_queue::wait_until("the study raises it", || {
                                urgency() == Urgency::Study
                            });
                            Ok(())
                        },
                        |_| false,
                        |_, ()| Ok(series()),
                    )
                })
            });
            gate.wait();
            work_queue::with_urgency(Urgency::Study, || {
                pages.read("ABC", end, 20, end, || panic!("a second read"))
            })
            .unwrap();
        });
    }
}
