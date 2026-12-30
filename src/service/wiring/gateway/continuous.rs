//! The bars of continuous futures, which Interactive Brokers gives no stream and no dated pages of:
//! every request ends now. One window of the newest bars is held for each market and length and
//! shared by all who read it. It is kept current with short reads of its newest bars, stays when a
//! request fails, and is never joined to bars of another contract.
//!
//! One read sends one request. After one that failed the window waits longer each time
//! ([`pause`]), and all windows that failed share one request in such a time, until one succeeds.
use crate::service::served::Served;
use crate::service::work_queue::{self, Urgency};
use local_charts_market::error::ErrorKind;
use local_charts_market::ports::gateway::{Bar, BarsRequest, Error};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{DataSource, Timeframe};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
/// The most windows held, and the most bars of one and of all: 16 MB at 64 bytes a bar.
const CAP: usize = 128;
const MAX_STORED: usize = 8_192;
const MAX_BARS: usize = 32 * MAX_STORED;
/// The bars a chart keeps asking for. Scripts and older pages want more, but once.
const CHART: usize = 500;
const FRESH: i64 = 30_000;
/// How long a window read while its market was shut serves until the market opens.
const SHUT: i64 = 15 * 60_000;
/// How long after a close the last bar can still change.
const SETTLED: i64 = 60_000;
/// Bars read again with the new ones, to compare with those held.
const OVERLAP: usize = 10;
/// Behind by more than this, a window is read whole: the market was shut or the link was down.
const MOST_BEHIND: i64 = 6 * 3_600_000;
/// The same request sooner than this counts against the pace.
const SAME: i64 = 15_000;

/// How long after the last of `tries` failures in a row the next request goes out.
fn pause(tries: u32, shut: bool) -> i64 {
    match tries {
        0 | 1 => SAME,
        2 => 30_000,
        3 => 60_000,
        _ if shut => SHUT,
        _ => 300_000,
    }
}

/// Whether the bars held answer in place of a request that failed for `reason`: it says nothing
/// that the person has to know or act on.
fn is_passing(reason: &Error) -> bool {
    match reason {
        Error::ConnectionLost | Error::TimedOut => true,
        Error::Refused { .. } => matches!(
            local_charts_market::ibkr_error(reason.clone()).kind,
            ErrorKind::RateLimited | ErrorKind::NoData
        ),
        _ => false,
    }
}

/// What a read sends.
#[derive(Clone, Copy)]
pub(super) enum Read {
    /// About so many of the newest bars, to join to those held.
    Tail(usize),
    Whole(usize),
}

/// What the market is and how it is asked.
pub(super) struct Source<'a, T> {
    pub(super) clock: fn() -> i64,
    /// Whether the market trades at a moment.
    pub(super) trades: &'a dyn Fn(i64) -> bool,
    /// Whether the bars held reach as far back as is wanted, though fewer than asked for.
    pub(super) covers: &'a dyn Fn(&[Bar]) -> bool,
    /// Waits for the turn to send a request, as urgent as its argument says at the time.
    pub(super) turn: &'a dyn Fn(&dyn Fn() -> Urgency) -> Result<T, Error>,
    pub(super) read: &'a dyn Fn(Read, T) -> Result<Vec<Bar>, Error>,
}

impl<T> Source<'_, T> {
    fn is_shut(&self, at: i64) -> bool {
        !(self.trades)(at) && !(self.trades)(at - SETTLED)
    }
}

#[derive(Clone)]
struct Page {
    rows: Vec<Bar>,
    /// How many were asked for.
    count: usize,
    /// When it was asked for: it may lack what traded since.
    asked_ms: i64,
    arrived_ms: i64,
    came: Instant,
    /// The bucket that was forming: a page of an earlier one lacks a bar.
    bucket: i64,
    /// The session of its last whole read ([`session`]).
    day: i64,
    /// Read with the market shut and its last bar settled: nothing is missing until it opens.
    complete: bool,
    /// Only a whole read brings it up to date.
    outdated: bool,
}

impl Page {
    fn new<T>(
        rows: Vec<Bar>,
        count: usize,
        asked_ms: i64,
        length: Timeframe,
        grid: Grid,
        source: &Source<'_, T>,
    ) -> Self {
        let mut page = Self {
            rows,
            count,
            asked_ms,
            arrived_ms: 0,
            came: Instant::now(),
            bucket: 0,
            day: session(grid, asked_ms),
            complete: false,
            outdated: false,
        };
        page.arrived(asked_ms, length, grid, source);
        page
    }

    fn arrived<T>(&mut self, asked_ms: i64, length: Timeframe, grid: Grid, source: &Source<'_, T>) {
        self.asked_ms = asked_ms;
        self.arrived_ms = (source.clock)();
        self.came = Instant::now();
        self.bucket = grid.bucket_start_ms(length, asked_ms);
        // A newest bar of an hour the market is thought to be shut in: its calendar is not the one
        // assumed, or this computer's clock is behind and it has opened. It is read on.
        let last = self.rows.last().and_then(|bar| bar.stamp.open_ms(grid));
        let trades = last.is_some_and(|open| {
            open > asked_ms || (length.is_intraday() && !(source.trades)(open))
        });
        self.complete = source.is_shut(asked_ms) && !trades;
    }

    fn is_fresh(&self, now: i64, shut: bool, bucket: i64) -> bool {
        let age = now - self.arrived_ms;
        // A clock that was set back makes no page fresh for longer.
        !self.outdated
            && if self.complete && shut {
                (-SHUT..SHUT).contains(&age)
            } else {
                self.bucket >= bucket && (-FRESH..FRESH).contains(&age)
            }
    }

    /// How many of the newest bars bring the page up to `now` and hold enough of its own to compare,
    /// `None` when it has to be read whole.
    fn behind(&self, grid: Grid, length: Timeframe, now: i64) -> Option<usize> {
        let open = |bar: &Bar| bar.stamp.open_ms(grid);
        let most = if length.is_intraday() {
            MOST_BEHIND
        } else {
            5 * DAY
        };
        // This computer's clock may run a little behind the bars.
        let gap = (now - self.rows.last().and_then(open)?).max(0);
        // Counted from a bar, not in bars: a thin market has few, and a break has none.
        let from = self.rows[self.rows.len().saturating_sub(OVERLAP + 1)..]
            .first()
            .and_then(open)?;
        let behind = ((now - from).max(0) / length.nominal_ms()) as usize + 2;
        // After a weekend that can be more than the page itself.
        (!self.outdated
            && self.day == session(grid, now)
            && gap < most
            && behind < self.count.max(self.rows.len()))
        .then_some(behind)
    }

    /// Puts `tail` over the newest bars. Only where it is the same series: every bar that had
    /// closed and that both hold has the same prices. After a contract roll that restates the
    /// history, or a correction, it says `false` and changes nothing. A late trade can change the
    /// volume of one bar. Another volume in all of them is another contract at the same prices.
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
            && closed
                .iter()
                .zip(tail)
                .any(|(held, new)| held.volume == new.volume)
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

/// The day of the session that `at` belongs to. On CME's clock it begins as the market opens, an
/// hour or more after the trading day does.
fn session(grid: Grid, at: i64) -> i64 {
    if grid.is_forex_day() {
        grid.session_at(at).0
    } else {
        grid.bucket_start_ms(Timeframe::DAY_1, at)
    }
}

/// Requests in a row that failed.
struct Failed {
    at_ms: i64,
    until_ms: i64,
    came: Instant,
    tries: u32,
    /// The shortest that did. When that can be for its length, it says nothing to a reader who asks
    /// for less.
    count: usize,
    reason: Error,
}

impl Failed {
    fn answers(&self, count: usize) -> bool {
        count >= self.count || !self.reason.is_for_its_length()
    }

    /// Lost with the connection, which says nothing of the request. It goes out again as soon as
    /// there is another connection, once.
    fn was_cut_off(&self) -> bool {
        self.tries == 1 && self.reason == Error::ConnectionLost
    }
}

/// The turn that all windows share to ask again.
struct Again {
    at_ms: i64,
    until_ms: i64,
    tries: u32,
}

#[derive(Default)]
struct Failures {
    of: HashMap<Key, Failed>,
    again: Option<Again>,
}

impl Failures {
    /// Whether `key` may be asked for at `now`. Only a window that failed before has to wait for a
    /// turn, and takes it.
    fn may_ask(&mut self, key: &Key, count: usize, now: i64, shut: bool) -> bool {
        let failed = self.of.get(key).filter(|failed| failed.answers(count));
        if failed.is_none_or(Failed::was_cut_off) {
            return true;
        }
        let again = self.again.as_ref();
        if again.is_some_and(|again| (again.at_ms..again.until_ms).contains(&now)) {
            return false;
        }
        let tries = again.map_or(1, |again| again.tries) + 1;
        self.again = Some(Again {
            at_ms: now,
            until_ms: now + pause(tries, shut),
            tries,
        });
        true
    }

    fn failed(&mut self, key: &Key, count: usize, reason: &Error, now: i64, shut: bool) {
        self.of
            .retain(|_, failed| (now - failed.at_ms).abs() < DAY / 2);
        let before = self.of.remove(key);
        let tries = before.as_ref().map_or(0, |failed| failed.tries) + 1;
        let mut failed = Failed {
            at_ms: now,
            until_ms: now + pause(tries, shut),
            came: Instant::now(),
            tries,
            count: before.map_or(count, |failed| failed.count.min(count)),
            reason: reason.clone(),
        };
        if failed.was_cut_off() {
            failed.until_ms = now;
        } else {
            let tries = self.again.as_ref().map_or(1, |again| again.tries);
            self.again = Some(Again {
                at_ms: now,
                until_ms: now + pause(tries, shut),
                tries,
            });
        }
        self.of.insert(key.clone(), failed);
    }

    fn answered(&mut self, key: &Key, count: usize) {
        self.again = None;
        if self
            .of
            .get(key)
            .is_some_and(|failed| failed.count <= count || !failed.reason.is_for_its_length())
        {
            self.of.remove(key);
        }
    }

    /// Nothing of what failed before holds any longer, but for the least time between two of the
    /// same request.
    fn forgive(&mut self, now: i64, key: Option<&Key>) {
        self.of.retain(|of, failed| {
            if key.is_some_and(|key| key != of) {
                return true;
            }
            failed.until_ms = failed.until_ms.min(failed.at_ms + SAME);
            (failed.at_ms..failed.at_ms + SAME).contains(&now)
        });
        self.again = None;
    }
}

struct Slot {
    opened: Instant,
    /// A request that waits for its turn can still grow for a longer study, and is as urgent as the
    /// most urgent of those who wait.
    readers: Mutex<(u64, Vec<(u64, Urgency, usize)>)>,
    /// Never locked while a request is out, so that a page that is still good is served meanwhile.
    page: Mutex<Option<Page>>,
    /// Held by the one who reads.
    reading: Mutex<()>,
}

impl Slot {
    fn new(page: Option<Page>) -> Self {
        Self {
            opened: Instant::now(),
            readers: Mutex::default(),
            page: Mutex::new(page),
            reading: Mutex::default(),
        }
    }

    fn join(&self, count: usize) -> Reading<'_> {
        let mut readers = lock(&self.readers);
        readers.0 += 1;
        let id = readers.0;
        readers.1.push((id, work_queue::urgency(), count));
        Reading(self, id)
    }

    fn urgency(&self) -> Urgency {
        let readers = lock(&self.readers);
        let most = readers.1.iter().map(|(_, urgency, _)| *urgency).min();
        most.unwrap_or(Urgency::Background)
    }

    /// The most bars anyone here asks for, below `limit`.
    fn wanted(&self, limit: usize) -> usize {
        let readers = lock(&self.readers);
        let counts = readers.1.iter().map(|(.., count)| *count);
        counts.filter(|count| *count < limit).max().unwrap_or(0)
    }
}

/// Takes its reader off the slot however the read ends.
struct Reading<'a>(&'a Slot, u64);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        lock(&self.0.readers).1.retain(|(id, ..)| *id != self.1);
    }
}

/// A market and the length of its bars. Every feed of it is the same request.
type Key = (String, Timeframe);

#[derive(Default)]
pub(super) struct Windows {
    slots: Mutex<HashMap<Key, (Instant, Arc<Slot>)>>,
    failures: Mutex<Failures>,
}

impl Windows {
    /// The next read of a window opened before `since` asks the program. Its bars stay for one that
    /// fails.
    pub(super) fn expire(&self, ticker: &str, length: Timeframe, since: Instant, now: i64) {
        let key = (ticker.to_owned(), length);
        if let Some((_, slot)) = lock(&self.slots).get_mut(&key)
            && slot.opened < since
        {
            let mut page = lock(&slot.page).clone();
            if let Some(page) = &mut page {
                page.outdated = true;
            }
            *slot = Arc::new(Slot::new(page));
            lock(&self.failures).forgive(now, Some(&key));
        }
    }

    /// The connection is another one, or was away.
    pub(super) fn clear(&self, now: i64) {
        lock(&self.slots).clear();
        lock(&self.failures).forgive(now, None);
    }

    fn slot(&self, key: &Key) -> Arc<Slot> {
        let mut slots = lock(&self.slots);
        if !slots.contains_key(key) && slots.len() >= CAP {
            let oldest = slots
                .iter()
                .filter(|(_, (_, slot))| Arc::strong_count(slot) == 1)
                .min_by_key(|(_, (used, _))| *used)
                .map(|(key, _)| key.clone());
            oldest.map(|key| slots.remove(&key));
        }
        let (used, slot) = slots
            .entry(key.clone())
            .or_insert_with(|| (Instant::now(), Arc::new(Slot::new(None))));
        *used = Instant::now();
        Arc::clone(slot)
    }

    /// Forgets the windows read longest ago until the rest fit in [`MAX_BARS`].
    fn bound(&self, key: &Key) {
        let mut slots = lock(&self.slots);
        let mut held: Vec<_> = slots
            .iter()
            .map(|(of, (used, slot))| {
                let bars = lock(&slot.page).as_ref().map_or(0, |page| page.rows.len());
                (*used, bars, of.clone())
            })
            .collect();
        held.sort_unstable_by_key(|(used, ..)| *used);
        let mut total: usize = held.iter().map(|(_, bars, _)| bars).sum();
        for (_, bars, of) in held {
            if total > MAX_BARS && of != *key {
                slots.remove(&of);
                total -= bars;
            }
        }
    }

    /// The newest bars of `request`, whose end is not looked at, and how they stand.
    pub(super) fn load<T>(
        &self,
        request: &BarsRequest<'_>,
        source: &Source<'_, T>,
    ) -> Result<(Vec<Bar>, Served), Error> {
        let (count, length) = (request.count, request.length);
        let grid = DataSource::Ibkr.market_grid(request.ticker);
        let key = (request.ticker.to_owned(), length);
        let came = Instant::now();
        let slot = self.slot(&key);
        let _reader = slot.join(count);
        let cut = |rows: &[Bar]| {
            let end = (source.clock)();
            let len =
                rows.partition_point(|b| b.stamp.open_ms(grid).is_some_and(|open| open <= end));
            rows[len.saturating_sub(count)..len].to_vec()
        };
        let holds = |page: &&Page| {
            page.count >= count || page.rows.len() >= count || (source.covers)(&page.rows)
        };
        let as_it_is = |page: &Page| {
            let now = (source.clock)();
            let served = Served {
                age: Duration::from_millis((now - page.asked_ms).max(0).unsigned_abs()),
                stale: page.outdated || !(page.complete && source.is_shut(now)),
            };
            Ok((cut(&page.rows), served))
        };
        // The bars there are, where a request failed for `reason` or may not go out yet.
        let instead = |page: Option<&Page>, reason: &Error| match page {
            Some(page) if is_passing(reason) => as_it_is(page),
            _ => Err(reason.clone()),
        };
        let ready = || {
            let kept = lock(&slot.page);
            let page = kept.as_ref().filter(holds);
            let now = (source.clock)();
            if let Some(page) = page
                && (page.is_fresh(now, source.is_shut(now), grid.bucket_start_ms(length, now))
                    || (page.came >= came && !page.outdated))
            {
                return Some(Ok((cut(&page.rows), Served::default())));
            }
            let failures = lock(&self.failures);
            let failed = failures
                .of
                .get(&key)
                .filter(|failed| failed.answers(count))?;
            (failed.came >= came || (failed.at_ms..failed.until_ms).contains(&now))
                .then(|| instead(page, &failed.reason))
        };
        if let Some(answer) = ready() {
            return answer;
        }
        let _reading = lock(&slot.reading);
        loop {
            if let Some(answer) = ready() {
                return answer;
            }
            let now = (source.clock)();
            let page = lock(&slot.page).clone();
            let held = page.as_ref().filter(holds);
            {
                let mut failures = lock(&self.failures);
                if !failures.may_ask(&key, count, now, source.is_shut(now))
                    && let Some(failed) = failures.of.get(&key)
                {
                    return instead(held, &failed.reason);
                }
            }
            let turn = match (source.turn)(&|| slot.urgency()) {
                Ok(turn) => turn,
                Err(reason) => return instead(held, &reason),
            };
            let asked = (source.clock)();
            let tail = held.and_then(|page| page.behind(grid, length, asked));
            let requested = if tail.is_some() {
                0
            } else {
                // Decided only now: a longer reader may have come. A chart's bars stay as many as
                // they were, though who asks now wants less.
                let limit = lock(&self.failures)
                    .of
                    .get(&key)
                    .map_or(MAX_STORED + 1, |failed| failed.count);
                let as_long = page.as_ref().map_or(0, |page| page.count.min(CHART));
                slot.wanted(limit).max(count).max(as_long)
            };
            let answer = (source.read)(tail.map_or(Read::Whole(requested), Read::Tail), turn);
            let rows = match answer {
                Ok(rows) => rows,
                Err(reason) => {
                    // Not sent: the program is away, which the link tells.
                    if !matches!(
                        reason,
                        Error::ConnectionLost | Error::TimedOut | Error::Refused { .. }
                    ) {
                        return Err(reason);
                    }
                    let no_data =
                        local_charts_market::ibkr_error(reason.clone()).kind == ErrorKind::NoData;
                    // So short a window can lie where nothing traded.
                    if tail.is_some()
                        && no_data
                        && let Some(page) = &mut *lock(&slot.page)
                        && !page.complete
                    {
                        page.outdated = true;
                    }
                    let now = (source.clock)();
                    let shut = source.is_shut(now);
                    lock(&self.failures).failed(&key, requested, &reason, now, shut);
                    // A longer read that failed for its length says nothing to who wants less.
                    continue;
                }
            };
            if tail.is_some() {
                let mut kept = lock(&slot.page);
                let Some(page) = &mut *kept else {
                    continue;
                };
                if !page.join(&rows, grid) {
                    // Another contract, or a correction. The next read takes the whole window.
                    page.outdated = true;
                    lock(&self.failures).answered(&key, page.count);
                    return as_it_is(page);
                }
                page.arrived(asked, length, grid, source);
                lock(&self.failures).answered(&key, page.count);
                return Ok((cut(&page.rows), Served::default()));
            }
            lock(&self.failures).answered(&key, requested);
            let open = |bar: &Bar| bar.stamp.open_ms(grid);
            if rows.iter().all(|bar| open(bar).is_some())
                && rows.windows(2).all(|pair| open(&pair[0]) < open(&pair[1]))
            {
                // Of a window too long to keep, its newest bars: they may have been restated.
                let over = rows.len().saturating_sub(MAX_STORED);
                let count = if over > 0 { MAX_STORED } else { requested };
                let page = Page::new(rows[over..].to_vec(), count, asked, length, grid, source);
                *lock(&slot.page) = Some(page);
                self.bound(&key);
            }
            return Ok((cut(&rows), Served::default()));
        }
    }
}
