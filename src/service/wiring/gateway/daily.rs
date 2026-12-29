//! Share daily pages and history-only continuous futures between the chart,
//! scripts and screener. Every page is private to a connected Gateway. A newer
//! connection gets new slots even if the previous socket is still answering.
use crate::service::work_queue::{self, Urgency};
use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Error};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{DataSource, Timeframe};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const CAP: usize = 128;
/// The longest page that is kept.
pub(super) const MAX_STORED: usize = 8_192;
/// The most bars all pages hold together: 16 MB at 64 bytes a bar.
const MAX_BARS: usize = 32 * MAX_STORED;
const FRESH: i64 = 30_000;
const PAST: i64 = 180_000;
/// How long a page read while its market was shut serves until the market opens.
const SHUT: i64 = 5 * 60_000;
/// How long after a close the last bar can still change.
const SETTLED: i64 = 60_000;
/// Bars read again with the new ones, to compare with those held.
const OVERLAP: i64 = 10;
/// Behind by more than this, a page is read whole: the market was shut or the link was down.
const MOST_BEHIND: i64 = 6 * 3_600_000;
/// The first pause after a refresh that failed. Each further one doubles it, three times.
const RETRY: i64 = 5_000;

type Key = (String, Timeframe, BarFeed, End);
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum End {
    Recent,
    Before(i64),
}
struct Page {
    /// When it came, on the clock its readers tell the time by.
    arrived_ms: i64,
    /// The bucket that was forming: a page of an earlier one lacks a bar.
    bucket: i64,
    /// The trading day of its last whole read.
    day: i64,
    /// Read with the market shut and its last bar settled.
    shut: bool,
    count: usize,
    rows: Vec<Bar>,
}

/// How a page that ends now is kept current with a read of its newest bars. For a series without a
/// stream of its own.
pub(super) struct Renewal<'a, T> {
    /// Whether the market trades at a moment.
    pub(super) trades: &'a dyn Fn(i64) -> bool,
    /// Reads about as many of the newest bars as it is told.
    pub(super) tail: &'a dyn Fn(usize, T) -> Result<Vec<Bar>, Error>,
}

impl Page {
    /// How many of the newest bars bring the page up to `now`, `None` when it has to be read whole.
    fn behind(&self, grid: Grid, length: Timeframe, now: i64) -> Option<usize> {
        let last = self.rows.last()?.stamp.open_ms(grid)?;
        let most = if length.is_intraday() {
            MOST_BEHIND
        } else {
            5 * DAY
        };
        let gap = now - last;
        (self.day == grid.bucket_start_ms(Timeframe::DAY_1, now) && (0..most).contains(&gap))
            .then(|| (gap / length.nominal_ms() + 1 + OVERLAP) as usize)
    }

    /// Puts `tail` over the newest bars. Only where it is the same series: every bar that had
    /// closed and that both hold has the same prices. After a contract roll that restates the
    /// history, or a correction, it says `false` and changes nothing.
    fn join(&mut self, tail: &[Bar], grid: Grid) -> bool {
        let open = |bar: &Bar| bar.stamp.open_ms(grid);
        // A window counted in seconds can begin inside its first bar.
        let Some((_, tail)) = tail.split_first() else {
            return false;
        };
        let Some(from) = tail.first().and_then(open) else {
            return false;
        };
        if tail.iter().any(|bar| open(bar).is_none())
            || tail.windows(2).any(|pair| open(&pair[0]) >= open(&pair[1]))
        {
            return false;
        }
        let at = self.rows.partition_point(|bar| open(bar) < Some(from));
        let Some((forming, closed)) = self.rows[at..].split_last() else {
            return false;
        };
        let prices = |bar: &Bar| [bar.open, bar.high, bar.low, bar.close];
        let same = closed.len() >= 2
            && tail.len() > closed.len()
            && closed
                .iter()
                .zip(tail)
                .all(|(held, new)| held.stamp == new.stamp && prices(held) == prices(new))
            && tail[closed.len()].stamp == forming.stamp;
        if same {
            self.rows.truncate(at);
            self.rows.extend_from_slice(tail);
            let over = self.rows.len().saturating_sub(MAX_STORED);
            self.rows.drain(..over);
        }
        same
    }
}

/// Whether a refresh that failed this way leaves the bars there are, as for a stream of a stock
/// (`bars::newest`).
fn keeps_the_page(reason: &Error) -> bool {
    matches!(
        reason,
        Error::Refused { .. } | Error::TimedOut | Error::ConnectionLost
    )
}

/// The program has no bars in so short a window: the market was shut all along.
fn is_empty_window(reason: &Error) -> bool {
    matches!(reason, Error::Refused { message, .. } if message.to_lowercase().contains("no data"))
}

/// A read that failed. When that can be for its length, it says nothing to a reader who asks for
/// less.
struct Failed {
    at: Instant,
    count: usize,
    reason: Error,
}

#[derive(Default)]
struct Answer {
    page: Option<Page>,
    /// The last failure of a longer read than `page`, or since it.
    failed: Option<Failed>,
    began: Began,
    /// How many refreshes of `page` failed in a row, and when the next may be tried.
    misses: u32,
    retry_ms: i64,
}

impl Answer {
    /// `reason` does not take the page away: it is served on while the program is left alone.
    fn miss(&mut self, now: i64) {
        self.retry_ms = now + (RETRY << self.misses.min(3));
        self.misses += 1;
    }
}

/// Where the market's days begin, as far as reads told.
#[derive(Default)]
struct Began {
    /// The latest first day asked for, of the reads that came with the earliest bar so far.
    asked: Option<(i64, i64)>,
    /// The market's first bar.
    known: Option<i64>,
}

/// How much further back a second read must have reached to show that nothing is there. A market can
/// have been halted on the first day one read asked for.
const FURTHER_BACK: i64 = 365 * DAY;

impl Began {
    /// Takes in a read that asked for the days from `from` on and came with `first`.
    fn learn(&mut self, from: i64, first: i64) {
        self.asked = Some(match self.asked {
            Some((_, earliest)) if earliest < first => return,
            Some((other, earliest)) if earliest == first => {
                if (other - from).abs() >= FURTHER_BACK {
                    self.known = Some(first);
                }
                (other.max(from), first)
            }
            _ => {
                self.known = None;
                (from, first)
            }
        });
    }
}

/// One who waits for a slot's page or reads it.
struct Reader {
    id: u64,
    urgency: Urgency,
    /// How many bars it asked for, unless its answer is too long to share.
    count: Option<usize>,
}

struct Slot {
    opened: Instant,
    /// A request that is waiting for the broker's pacing window can still
    /// grow to serve a longer study, and is as urgent as the most urgent of
    /// those who wait. Never hold the slots map while waiting.
    readers: Mutex<(u64, Vec<Reader>)>,
    /// How many bars `answer` holds.
    held: AtomicUsize,
    answer: Mutex<Answer>,
}

/// Takes its reader off the slot however the read ends.
struct Reading<'a>(&'a Slot, u64);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        lock(&self.0.readers).1.retain(|reader| reader.id != self.1);
    }
}

impl Slot {
    fn join(&self, count: usize) -> Reading<'_> {
        let mut readers = lock(&self.readers);
        readers.0 += 1;
        let id = readers.0;
        readers.1.push(Reader {
            id,
            urgency: work_queue::urgency(),
            // A caller requesting more than the per-page memory limit needs its
            // own response. Promoting another read to it would only duplicate it.
            count: (count <= MAX_STORED).then_some(count),
        });
        Reading(self, id)
    }

    fn urgency(&self) -> Urgency {
        let readers = lock(&self.readers);
        let most = readers.1.iter().map(|reader| reader.urgency).min();
        most.unwrap_or(Urgency::Background)
    }

    /// The most bars anyone here asks for, of those `failed` does not already answer.
    fn wanted(&self, failed: Option<&Failed>) -> usize {
        let counts = lock(&self.readers);
        let asked = counts.1.iter().filter_map(|reader| reader.count);
        asked
            .filter(|count| failed.is_none_or(|failed| *count < failed.count))
            .max()
            .unwrap_or(0)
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
    let days = since + count;
    // A read of few days is as long as five sessions a week, but for one of its own holidays. This
    // one ends at another date than it was meant for, so they are counted here.
    let total = if days <= super::bars::FEW_DAYS {
        days + days / 10
    } else {
        days
    };
    (since <= count && total <= MAX_STORED).then_some(total)
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            opened: Instant::now(),
            readers: Mutex::default(),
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
    /// How old the newest bars of a series are when they are served because a refresh failed.
    pub(super) fn stale(&self, ticker: &str, length: Timeframe, now: i64) -> Option<i64> {
        let slots: Vec<_> = lock(&self.slots)
            .iter()
            .filter(|((id, frame, _, end), _)| {
                id == ticker && *frame == length && *end == End::Recent
            })
            .map(|(_, (_, slot))| Arc::clone(slot))
            .collect();
        slots
            .iter()
            .filter_map(|slot| {
                let answer = slot.answer.try_lock().ok()?;
                let page = answer.page.as_ref().filter(|_| answer.misses > 0)?;
                Some((now - page.arrived_ms).max(0))
            })
            .max()
    }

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
    /// `fetch` makes it. A read made longer for another reader, and failed for its length, is made
    /// once more as long as this one asked.
    ///
    /// A continuous reader estimates a wider window to reach a date in
    /// the past. If the cache already holds enough *traded* bars at that
    /// date, a weekend or other gap must not trigger a second wire read.
    /// `covers` says so of a page, and is told whether it begins where
    /// the market does.
    pub(super) fn load<T>(
        &self,
        request: &BarsRequest<'_>,
        now: i64,
        reserve: impl Fn(&dyn Fn() -> Urgency) -> Result<T, Error>,
        covers: impl Fn(&[Bar], bool) -> bool,
        fetch: impl Fn(usize, T) -> Result<Vec<Bar>, Error>,
    ) -> Result<Vec<Bar>, Error> {
        self.load_renewed(request, now, None, reserve, covers, fetch)
    }

    /// [`Self::load`] of a page that `renewal` keeps current: while its market is shut it is seldom
    /// read, a refresh reads the newest bars alone where they join the ones held, and one that fails
    /// leaves the page ([`Self::stale`] tells its age).
    pub(super) fn load_renewed<T>(
        &self,
        request: &BarsRequest<'_>,
        now: i64,
        renewal: Option<&Renewal<'_, T>>,
        reserve: impl Fn(&dyn Fn() -> Urgency) -> Result<T, Error>,
        covers: impl Fn(&[Bar], bool) -> bool,
        fetch: impl Fn(usize, T) -> Result<Vec<Bar>, Error>,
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
        // A page of the newest bars is over at the instrument's actual rollover. A Globex
        // trading day can change before UTC midnight.
        let bucket = grid.bucket_start_ms(length, now);
        let key = (
            ticker.to_owned(),
            length,
            feed,
            if current {
                End::Recent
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
        let came = Instant::now();
        let _reading = slot.join(count);
        let mut answer = lock(&slot.answer);
        let first = |rows: &[Bar]| rows.first().and_then(|bar| bar.stamp.open_ms(grid));
        let cut = |rows: &[Bar]| {
            let len =
                rows.partition_point(|b| b.stamp.open_ms(grid).is_some_and(|open| open < end));
            rows[len.saturating_sub(count)..len].to_vec()
        };
        let clock = || now.saturating_add(came.elapsed().as_millis() as i64);
        let known = answer.began.known;
        let serves = |page: &Page| {
            page.count >= count
                || page.rows.len() >= count
                || covers(&page.rows, known.is_some() && known == first(&page.rows))
        };
        let held = answer.page.as_ref().is_some_and(&serves);
        let is_shut = |at: i64| {
            renewal.is_some_and(|renewal| {
                !(renewal.trades)(at) && !(renewal.trades)(at.saturating_sub(SETTLED))
            })
        };
        if held && let Some(page) = &answer.page {
            let age = now - page.arrived_ms;
            let fresh = if page.shut && is_shut(now) {
                (-SHUT..SHUT).contains(&age)
            } else {
                (!current || page.bucket >= bucket) && (-ttl..ttl).contains(&age)
            };
            if fresh || (answer.misses > 0 && now < answer.retry_ms) {
                return Ok(cut(&page.rows));
            }
        }
        if held
            && let Some(renewal) = renewal
            && let Some(wanted) = answer
                .page
                .as_ref()
                .and_then(|page| page.behind(grid, length, now))
        {
            let tail = reserve(&|| slot.urgency()).and_then(|turn| (renewal.tail)(wanted, turn));
            match tail {
                Ok(tail) => {
                    if let Some(page) = &mut answer.page
                        && page.join(&tail, grid)
                    {
                        page.arrived_ms = clock();
                        page.bucket = bucket;
                        page.shut = is_shut(now) && !trades_when_shut(page, length, grid, renewal);
                        slot.held.store(page.rows.len(), Ordering::Relaxed);
                        let rows = cut(&page.rows);
                        answer.misses = 0;
                        answer.failed = None;
                        return Ok(rows);
                    }
                }
                Err(reason) if is_empty_window(&reason) => {}
                Err(reason) if keeps_the_page(&reason) => {
                    answer.miss(clock());
                    return Ok(answer.page.as_ref().map_or_else(Vec::new, |p| cut(&p.rows)));
                }
                Err(reason) => return Err(reason),
            }
        }
        if let Some(failed) = &answer.failed
            && (count >= failed.count || !failed.reason.is_for_its_length())
            && (failed.at >= came || failed.at.elapsed() < Duration::from_secs(3))
        {
            return Err(failed.reason.clone());
        }
        let mut alone = false;
        let (requested, mut rows) = loop {
            let requested = Cell::new(count);
            let rows = reserve(&|| slot.urgency()).and_then(|turn| {
                // Decide the duration only once IBKR is ready. If a new, longer
                // reader arrives later, it checks the actual coverage when we finish.
                if !alone {
                    requested.set(slot.wanted(answer.failed.as_ref()).max(count));
                }
                fetch(requested.get(), turn)
            });
            let requested = requested.get();
            match rows {
                Ok(rows) => break (requested, rows),
                Err(reason) => {
                    alone = true;
                    let again = requested > count && reason.is_for_its_length();
                    answer.failed = Some(Failed {
                        at: Instant::now(),
                        count: requested,
                        reason: reason.clone(),
                    });
                    if again {
                        continue;
                    }
                    if held && renewal.is_some() && keeps_the_page(&reason) {
                        answer.miss(clock());
                        return Ok(answer.page.as_ref().map_or_else(Vec::new, |p| cut(&p.rows)));
                    }
                    return Err(reason);
                }
            }
        };
        if answer
            .failed
            .as_ref()
            .is_some_and(|failed| failed.count <= requested)
        {
            answer.failed = None;
        }
        // Preserve order and place a ceiling on retained memory. Larger windows
        // are still returned intact to the caller. Empty answers can be shared.
        if rows.len() <= MAX_STORED
            && rows.iter().all(|b| b.stamp.open_ms(grid).is_some())
            && rows
                .windows(2)
                .all(|p| p[0].stamp.open_ms(grid) < p[1].stamp.open_ms(grid))
        {
            slot.held.store(rows.len(), Ordering::Relaxed);
            if length == Timeframe::DAY_1
                && let Some(first) = first(&rows)
            {
                let back = super::bars::days_back(requested, feed);
                answer
                    .began
                    .learn(end.saturating_sub(back.saturating_mul(DAY)), first);
            }
            let mut page = Page {
                arrived_ms: clock(),
                bucket,
                day: grid.bucket_start_ms(Timeframe::DAY_1, now),
                shut: is_shut(now),
                count: requested,
                rows: rows.clone(),
            };
            if let Some(renewal) = renewal {
                page.shut &= !trades_when_shut(&page, length, grid, renewal);
            }
            answer.page = Some(page);
            answer.misses = 0;
            drop(answer);
            self.bound(&slot);
        }
        // A wider answer belongs to the cache. Each reader gets only its
        // own trailing window, with the same boundary on hits and misses.
        rows.retain(|bar| bar.stamp.open_ms(grid).is_some_and(|open| open < end));
        rows.drain(..rows.len().saturating_sub(count));
        Ok(rows)
    }
}

/// Whether the newest bar is of an hour the market is thought to be shut in: its calendar is not
/// the one assumed (a holiday's, or a market that trades at weekends), so it is read on.
fn trades_when_shut<T>(
    page: &Page,
    length: Timeframe,
    grid: Grid,
    renewal: &Renewal<'_, T>,
) -> bool {
    length.is_intraday()
        && page
            .rows
            .last()
            .and_then(|bar| bar.stamp.open_ms(grid))
            .is_some_and(|open| !(renewal.trades)(open))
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
            fetch: impl Fn() -> Result<Vec<Bar>, Error>,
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
                |_, whole| whole,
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
                                        .any(|(_, s)| s.wanted(None) == 180)
                                },
                            );
                            Ok(())
                        },
                        |_, whole| whole,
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
                    |_, whole| whole,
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
            .map(|(_, slot)| lock(&slot.answer).page.as_ref().unwrap().rows.len())
            .sum();
        assert_eq!(held, MAX_BARS);
        assert_eq!(size_of::<Bar>(), 64);
        let refetched = |ticker: &str| {
            let asked = Cell::new(false);
            pages
                .read(ticker, end, 5, end, || {
                    asked.set(true);
                    Ok(days(last - 4, last))
                })
                .unwrap();
            asked.get()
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
        // One read that reaches further back shows that nothing is there.
        let asked = Cell::new(0);
        for count in [5_000, 6_000, 8_000] {
            let more = pages.read("NEW", end, count, end, || {
                asked.set(asked.get() + 1);
                listed()
            });
            assert_eq!(more.unwrap().len(), 200);
        }
        assert_eq!(asked.get(), 1);
        // A page that holds nothing for its reader is not the answer, wherever it begins.
        let request = BarsRequest {
            ticker: "NEW",
            feed: BarFeed::Regular,
            length: Timeframe::DAY_1,
            before_ms: Some(end),
            count: 7_000,
        };
        let asked = Cell::new(false);
        let before = |_: &[Bar], _: bool| false;
        let read = |_, ()| {
            asked.set(true);
            listed()
        };
        pages.load(&request, end, |_| Ok(()), before, read).unwrap();
        assert!(asked.get());
        // Fewer bars than asked for, from where they were asked: a market halted for a year.
        let halted = || {
            let mut rows = days(18_550, 18_800);
            rows.extend(days(19_400, 20_000));
            Ok(rows)
        };
        assert_eq!(
            pages.read("HALT", end, 1_000, end, halted).unwrap().len(),
            852
        );
        let longer = pages
            .read("HALT", end, 5_000, end, || Ok(days(16_000, 20_000)))
            .unwrap();
        assert_eq!(longer.len(), 4_001);
    }

    /// Reads `count` bars on a thread whose longer reader `more` joins it once it is on the wire
    /// or, with `queued`, before. The longer request is never answered; `counts` are the requests.
    fn joined(count: usize, more: usize, queued: bool) -> (Vec<usize>, [bool; 2]) {
        let pages = Pages::default();
        let end = DAY * 201;
        let request = |count| BarsRequest {
            ticker: "NEW",
            feed: BarFeed::Regular,
            length: Timeframe::DAY_1,
            before_ms: Some(end),
            count,
        };
        let counts = Mutex::new(Vec::new());
        let gate = std::sync::Barrier::new(2);
        let longer_waits = || {
            gate.wait();
            work_queue::wait_until("the longer reader joins", || {
                let slots = lock(&pages.slots);
                slots.values().any(|(_, slot)| slot.wanted(None) == more)
            });
        };
        let long = count.max(more).min(5_000);
        let answer = |count: usize| {
            lock(&counts).push(count);
            if count >= long {
                Err(Error::TimedOut)
            } else {
                Ok(series())
            }
        };
        let ended = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                let waited = Cell::new(false);
                let once = |now: bool| {
                    if now && !waited.replace(true) {
                        longer_waits();
                    }
                };
                pages.load(
                    &request(count),
                    end,
                    |_| {
                        once(queued);
                        Ok(())
                    },
                    |_, whole| whole,
                    |count, ()| {
                        once(!queued);
                        answer(count)
                    },
                )
            });
            gate.wait();
            let second = pages.load(
                &request(more),
                end,
                |_| Ok(()),
                |_, whole| whole,
                |count, ()| answer(count),
            );
            [first.join().unwrap().is_ok(), second.is_ok()]
        });
        // The failure leaves nothing behind that makes a short read long.
        let after = pages
            .load(
                &request(2_000),
                end,
                |_| Ok(()),
                |_, whole| whole,
                |count, ()| answer(count),
            )
            .unwrap();
        assert_eq!(after.len(), 200);
        (counts.into_inner().unwrap(), ended)
    }

    #[test]
    fn a_failed_long_read_fails_nobody_who_asked_for_less_and_is_not_repeated() {
        // The study's own days still come when the backfill that joined it is never answered.
        assert_eq!(
            joined(140, 5_000, true),
            (vec![5_000, 140, 2_000], [true, false])
        );
        // Longer than the one that failed: the same answer, without asking.
        assert_eq!(
            joined(5_000, 6_000, false),
            (vec![5_000, 2_000], [false, false])
        );
    }

    #[test]
    fn a_refusal_that_is_not_for_the_length_answers_every_reader() {
        let pages = Pages::default();
        let refused = || {
            Err(Error::Refused {
                code: 162,
                message: "Trading TWS session is connected from a different IP address".into(),
            })
        };
        let end = DAY * 20_001;
        let asked = Cell::new(0);
        for count in [6_000, 1_000, 250] {
            let answer = pages.read("AAA", end, count, end, || {
                asked.set(asked.get() + 1);
                refused()
            });
            assert_eq!(answer, refused());
        }
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_halt_over_the_first_day_asked_for_is_not_the_listing() {
        let pages = Pages::default();
        let end = DAY * 20_001;
        // A thousand days are asked for from day 18,541 on, inside the halt.
        let read = pages.read("HALT", end, 1_000, end, || Ok(days(18_700, 20_000)));
        assert_eq!(read.unwrap().len(), 1_000);
        let longer = pages.read("HALT", end, 5_000, end, || {
            let mut rows = days(16_000, 18_000);
            rows.extend(days(18_700, 20_000));
            Ok(rows)
        });
        assert_eq!(longer.unwrap().len(), 2_001 + 1_301);
        // Two reads that both begin inside it are no proof when they begin close together.
        let mut began = Began::default();
        began.learn(18_541 * DAY, 18_700 * DAY);
        began.learn(18_441 * DAY, 18_700 * DAY);
        assert_eq!(began.known, None);
    }

    #[test]
    fn days_before_a_past_date_are_all_there_in_a_read_that_ends_now() {
        use local_charts_market_core::market::session::{self, is_trading_day};
        let today = 20_816;
        let now = session::open_ms(today) + 3_600_000;
        for count in [60, 200, 300, 500, 750, 1_000, 1_017, 1_100, 1_900, 2_100] {
            for back in 1..400 {
                let date = today - back;
                let window =
                    count_from_now(Grid::UsEquities, BarFeed::Regular, date * DAY, count, now);
                let Some(window) = window else { continue };
                let from = today - super::super::bars::days_back(window, BarFeed::Regular);
                let held = (from..date).filter(|day| is_trading_day(*day)).count();
                assert!(held >= count, "{count} days {back} back: {held}");
            }
        }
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
        // With the holidays there can be.
        assert!((1_170..1_195).contains(&total), "{total}");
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
                        |_, whole| whole,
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
