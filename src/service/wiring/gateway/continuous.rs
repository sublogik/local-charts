//! The bars of continuous futures, which Interactive Brokers gives no stream and no dated pages of:
//! every request ends now. One window of the newest bars is held for each market and length and
//! shared by all who read it. It is kept current with short reads of its newest bars, stays when a
//! request fails, and is never joined to bars of another contract.
//!
//! When a request may go out, looked at each time and stored nowhere:
//! - The same one never goes out twice within [`SAME`].
//! - After a failure its window waits ([`Failed::wait`]). No other window's answer or failure
//!   changes that.
//! - All windows together send [`BUDGET`] requests in [`SPAN`] that follow a failure. First loads
//!   and the refreshes of windows that are well do not count.
use crate::service::served::Served;
use crate::service::work_queue::{self, Urgency};
use local_charts_market::error::ErrorKind;
use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, Error};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{DataSource, Timeframe};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
/// The most windows held, the most bars of one, which is the most a reader can ask for, and of all:
/// 64 MB at 64 bytes a bar, or sixty charts of a lifetime of days.
const CAP: usize = 128;
pub(super) const MOST: usize = 50_000;
const MAX_BARS: usize = 1 << 20;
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
/// The least time between two of the same request.
const SAME: i64 = 15_000;
/// How often a market is asked again that the account may not read or the program does not know.
const DENIED: i64 = 300_000;
/// How many requests that follow a failure all windows together send in a time.
const BUDGET: usize = 30;
const SPAN: i64 = 600_000;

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

fn is_no_data(reason: &Error) -> bool {
    local_charts_market::ibkr_error(reason.clone()).kind == ErrorKind::NoData
}

/// Whether the account may not read the market, or the program does not know it.
fn is_denied(reason: &Error) -> bool {
    let kind = local_charts_market::ibkr_error(reason.clone()).kind;
    matches!(kind, ErrorKind::NotInPlan | ErrorKind::UnknownSymbol)
}

/// What a read sends: about so many of the newest bars, to join to those held, or a whole window.
#[derive(Clone, Copy)]
pub(super) enum Read {
    Tail(usize),
    Whole(usize),
}

/// Why there is no answer for now, though one may come.
fn too_soon() -> Error {
    Error::Refused {
        code: 162,
        message: "Historical data request pacing violation".into(),
    }
}

/// What the market is and how it is asked.
pub(super) struct Source<'a, T> {
    pub(super) clock: fn() -> i64,
    /// Whether the market trades at a moment.
    pub(super) trades: &'a dyn Fn(i64) -> bool,
    /// Whether the bars held reach as far back as is wanted, though fewer than asked for.
    pub(super) covers: &'a dyn Fn(&[Bar]) -> bool,
    /// Counts rounded to the same days or years, or capped at the same limit, are one request.
    pub(super) same_window: &'a dyn Fn(Read, Read) -> bool,
    /// Waits for the turn to send a request, as urgent as its argument says at the time.
    pub(super) turn: &'a dyn Fn(&dyn Fn() -> Urgency) -> Result<T, Error>,
    pub(super) read: &'a dyn Fn(Read, T) -> Result<Vec<Bar>, Error>,
    /// Whether the last read sent its request. While the program is away none does.
    pub(super) was_sent: &'a dyn Fn() -> bool,
}

impl<T> Source<'_, T> {
    /// Whether asking for `count` bars sends at least the window for `wanted`.
    fn reaches(&self, count: usize, wanted: usize) -> bool {
        count >= wanted || (self.same_window)(Read::Whole(count), Read::Whole(wanted))
    }

    fn is_shut(&self, at: i64) -> bool {
        !(self.trades)(at) && !(self.trades)(at - SETTLED)
    }
}

#[derive(Clone)]
struct Page {
    rows: Vec<Bar>,
    preview_epoch: u64,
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
        preview_epoch: u64,
        count: usize,
        asked_ms: i64,
        length: Timeframe,
        grid: Grid,
        source: &Source<'_, T>,
    ) -> Self {
        let mut page = Self {
            rows,
            preview_epoch,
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
        // A newest bar of an hour the market is thought to be shut in: its calendar is not the one
        // assumed, or this computer's clock is behind and it has opened. It is read on.
        let last = self.rows.last().and_then(|bar| bar.stamp.open_ms(grid));
        self.bucket = grid.bucket_start_ms(length, asked_ms);
        if last < Some(self.bucket) && !(source.trades)(asked_ms - SAME) {
            // Asked as the market opened, before its first trade: that may be there by now.
            self.bucket -= 1;
        }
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
                (0..SAME).contains(&(now - self.asked_ms))
                    || (self.bucket >= bucket && (-FRESH..FRESH).contains(&age))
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
            let over = self.rows.len().saturating_sub(MOST);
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

/// Requests of a window in a row that failed.
#[derive(Clone)]
struct Failed {
    at_ms: i64,
    came: Instant,
    /// None after the link was away or a person reloaded: the next one is due soon.
    tries: u32,
    /// The shortest that failed.
    count: usize,
    /// Who asks for fewer bars is not concerned: a failure for its length says nothing to them, and
    /// they may have had an answer since.
    from: usize,
    /// When it was due and [`BUDGET`] was spent.
    denied_ms: Option<i64>,
    reason: Error,
}

impl Failed {
    /// How long after it the next request goes out, as the market stands at `now`. `settled` is
    /// that bars are held which nothing can be added to until it opens.
    fn wait<T>(&self, now: i64, settled: bool, source: &Source<'_, T>) -> i64 {
        if settled {
            return SHUT;
        }
        if self.tries == 0 {
            return SAME;
        }
        if is_denied(&self.reason) {
            return DENIED;
        }
        if self.has_opened(now, source) {
            return SAME;
        }
        match self.tries {
            1 => SAME,
            2 => 30_000,
            3 => 60_000,
            _ => 300_000,
        }
    }

    /// Whether the market has opened since.
    fn has_opened<T>(&self, now: i64, source: &Source<'_, T>) -> bool {
        source.is_shut(self.at_ms) && !source.is_shut(now)
    }
}

/// What was last sent for a window and how that went. It stays when the bars go.
#[derive(Clone, Default)]
struct Asked {
    tail: Option<(i64, usize)>,
    /// When a whole window was, and of how many bars.
    whole: Option<(i64, usize)>,
    failed: Option<Failed>,
}

impl Asked {
    /// Whether `read` is what went out less than [`SAME`] ago. A genuinely shorter
    /// window can still go out after the longer one failed for its length.
    fn is_same<T>(&self, read: Read, now: i64, source: &Source<'_, T>) -> bool {
        let recent = |at| (at..at + SAME).contains(&now);
        let covers = |of| match read {
            Read::Tail(_) => (source.same_window)(Read::Whole(of), read),
            Read::Whole(count) => {
                let from = self.failed.as_ref().map_or(0, |failed| failed.from);
                source.reaches(of, count)
                    && (source.reaches(count, from) || !source.reaches(of, from))
            }
        };
        self.tail.is_some_and(|(at, count)| {
            recent(at)
                && (matches!(read, Read::Tail(_)) || (source.same_window)(Read::Tail(count), read))
        }) || self.whole.is_some_and(|(at, of)| recent(at) && covers(of))
    }

    /// The failure that concerns a reader of `count` bars.
    fn failure<T>(&self, count: usize, source: &Source<'_, T>) -> Option<&Failed> {
        self.failed
            .as_ref()
            .filter(|failed| source.reaches(count, failed.from))
    }

    fn failed<T>(&mut self, read: Read, held: usize, reason: &Error, source: &Source<'_, T>) {
        let now = (source.clock)();
        let before = self.failed.take();
        let (count, for_length) = match read {
            Read::Tail(_) => (held, false),
            Read::Whole(count) => (count, reason.is_for_its_length()),
        };
        let fewest = before
            .as_ref()
            .map_or(count, |failed| failed.count.min(count));
        let tries = before
            .filter(|failed| !failed.has_opened(now, source))
            .map_or(0, |failed| failed.tries);
        self.failed = Some(Failed {
            at_ms: now,
            came: Instant::now(),
            tries: tries + 1,
            count: fewest,
            from: if for_length { fewest } else { 0 },
            denied_ms: None,
            reason: reason.clone(),
        });
    }

    fn answered<T>(&mut self, count: usize, source: &Source<'_, T>) {
        self.failed = self
            .failed
            .take()
            .filter(|failed| !source.reaches(count, failed.count));
        if let Some(failed) = &mut self.failed {
            failed.from = failed.count;
        }
    }
}

#[derive(Default)]
struct Ledger {
    of: HashMap<Key, Asked>,
    /// When the requests that followed a failure went out.
    again: VecDeque<i64>,
}

impl Ledger {
    /// Takes one of the [`BUDGET`] for `key`, if one is left when those have had theirs who were
    /// denied one and wait longer.
    fn take(&mut self, key: &Key, now: i64) -> bool {
        self.again.retain(|at| (now - at).abs() < SPAN);
        let failed = |asked: &Asked| asked.failed.as_ref().map(|failed| failed.at_ms);
        let since = self.of.get(key).and_then(failed);
        let longer = self.of.values().filter_map(|asked| asked.failed.as_ref());
        let longer = longer.filter(|failed| {
            Some(failed.at_ms) < since && failed.denied_ms.is_some_and(|at| (now - at).abs() < SAME)
        });
        let left = self.again.len() + longer.count() < BUDGET;
        if left {
            self.again.push_back(now);
        } else if let Some(asked) = self.of.get_mut(key)
            && let Some(failed) = &mut asked.failed
        {
            failed.denied_ms = Some(now);
        }
        left
    }

    fn give_back(&mut self, at: i64) {
        if let Some(index) = self.again.iter().position(|taken| *taken == at) {
            self.again.remove(index);
        }
    }

    /// Notes that `read` goes out, and returns what stood before.
    fn sent(&mut self, key: &Key, read: Read, now: i64) -> Asked {
        self.of.retain(|of, asked| {
            let last = asked.tail.max(asked.whole);
            of == key || last.is_some_and(|(at, _)| (now - at).abs() < DAY / 2)
        });
        let asked = self.of.entry(key.clone()).or_default();
        let before = asked.clone();
        match read {
            Read::Tail(count) => asked.tail = Some((now, count)),
            Read::Whole(count) => asked.whole = Some((now, count)),
        }
        before
    }
}

#[derive(Default)]
struct Slot {
    /// A request that waits for its turn can still grow for a longer study, and is as urgent as the
    /// most urgent of those who wait.
    readers: Mutex<(u64, Vec<(u64, Urgency, usize)>)>,
    /// Never locked while a request is out, so that a page that is still good is served meanwhile.
    page: Mutex<Option<Page>>,
    /// Held by the one who reads.
    reading: Mutex<()>,
}

impl Slot {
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

    /// The most bars anyone here asks for in a window that can still be read.
    fn wanted(&self, allowed: impl Fn(usize) -> bool) -> usize {
        let readers = lock(&self.readers);
        let counts = readers.1.iter().map(|(.., count)| *count);
        counts.filter(|count| allowed(*count)).max().unwrap_or(0)
    }
}

/// Takes its reader off the slot however the read ends.
struct Reading<'a>(&'a Slot, u64);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        lock(&self.0.readers).1.retain(|(id, ..)| *id != self.1);
    }
}

/// A market, bar length, and feed (as-traded vs. back-adjusted, last trade vs. settlement).
type Key = (String, Timeframe, BarFeed);

/// Like the CONTFUT contract in `bars`, keep the root, exchange and currency. The last
/// component of a continuous listing is the current front's id and never goes on the wire.
fn window_key(ticker: &str, length: Timeframe, feed: BarFeed) -> Key {
    let market = ticker.rsplit_once('.').map_or(ticker, |(market, _)| market);
    (market.to_owned(), length, feed)
}

#[derive(Default)]
pub(super) struct Windows {
    slots: Mutex<HashMap<Key, (Instant, Arc<Slot>)>>,
    ledger: Mutex<Ledger>,
}

impl Windows {
    /// A first frame must never wait for the connection, a longer read or a lock.
    /// This read cannot extend retention or affect pacing or chart freshness.
    pub(super) fn preview(
        &self,
        ticker: &str,
        length: Timeframe,
        feed: BarFeed,
        epoch: u64,
        now: i64,
        count: usize,
    ) -> Option<(i64, Vec<Bar>)> {
        let key = window_key(ticker, length, feed);
        let slot = Arc::clone(&self.slots.try_lock().ok()?.get(&key)?.1);
        let held = slot.page.try_lock().ok()?;
        let page = held.as_ref().filter(|page| page.preview_epoch == epoch)?;
        let grid = DataSource::Ibkr.market_grid(ticker);
        let end = page
            .rows
            .partition_point(|bar| bar.stamp.open_ms(grid).is_some_and(|open| open <= now));
        Some((
            page.asked_ms,
            page.rows[end.saturating_sub(count)..end].to_vec(),
        ))
    }

    /// A person reloads: the next read asks the program, unless the bars came after `since`. They
    /// stay for one that fails.
    pub(super) fn expire(&self, ticker: &str, length: Timeframe, since: Instant) {
        let market = ticker.rsplit_once('.').map_or(ticker, |(market, _)| market);
        for ((key_market, key_length, _), (_, slot)) in lock(&self.slots).iter() {
            if key_market == market
                && *key_length == length
                && let Some(page) = &mut *lock(&slot.page)
                && page.came < since
            {
                page.outdated = true;
            }
        }
        for ((key_market, key_length, _), asked) in lock(&self.ledger).of.iter_mut() {
            if key_market == market
                && *key_length == length
                && let Some(failed) = &mut asked.failed
                && failed.came < since
                && !is_denied(&failed.reason)
            {
                failed.tries = 0;
            }
        }
    }

    /// The connection is another one, or was away. The bars stay until newer ones come.
    pub(super) fn renew(&self) {
        for (_, slot) in lock(&self.slots).values() {
            if let Some(page) = &mut *lock(&slot.page) {
                page.outdated |= !page.complete;
            }
        }
        for asked in lock(&self.ledger).of.values_mut() {
            if let Some(failed) = &mut asked.failed {
                failed.tries = 0;
            }
        }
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
            .or_insert_with(|| (Instant::now(), Arc::default()));
        *used = Instant::now();
        Arc::clone(slot)
    }

    /// Forgets the bars read longest ago until the rest fit in [`MAX_BARS`].
    fn bound(&self, key: &Key) {
        let slots = lock(&self.slots);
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
                *lock(&slots[&of].1.page) = None;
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
        let preview_epoch = crate::service::ibkr::preview::memory_epoch();
        let (count, length) = (request.count, request.length);
        let grid = DataSource::Ibkr.market_grid(request.ticker);
        let key = window_key(request.ticker, length, request.feed);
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
            page.rows.len() >= count
                || source.reaches(page.count, count)
                || (source.covers)(&page.rows)
        };
        // A short reader still refreshes the held chart. Apply the same duration to its
        // wait, its retry budget and the actual request after it has waited for a turn.
        let planned = |kept: Option<&Page>, now| {
            let tail = kept
                .filter(holds)
                .and_then(|page| page.behind(grid, length, now));
            let wanted = if tail.is_some() {
                count
            } else {
                count.max(kept.map_or(0, |page| page.count.min(CHART)))
            };
            (tail, wanted)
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
        // Bars there are deny that there is no data: a reader of older ones would take it for the
        // start of the history.
        let instead = |page: Option<&Page>, reason: &Error| match page {
            Some(page) if holds(&page) && is_passing(reason) => as_it_is(page),
            Some(page) if !page.rows.is_empty() && is_no_data(reason) => Err(too_soon()),
            _ => Err(reason.clone()),
        };
        let ready = || {
            let kept = lock(&slot.page);
            let page = kept.as_ref().filter(holds);
            let now = (source.clock)();
            let shut = source.is_shut(now);
            if let Some(page) = page
                && (page.is_fresh(now, shut, grid.bucket_start_ms(length, now))
                    || (page.came >= came && !page.outdated))
            {
                let age = Duration::from_millis((now - page.asked_ms).max(0).unsigned_abs());
                return Some(Ok((cut(&page.rows), Served { age, stale: false })));
            }
            let ledger = lock(&self.ledger);
            let asked = ledger.of.get(&key)?;
            let (tail, wanted) = planned(kept.as_ref(), now);
            if let Some(failed) = asked.failure(wanted, source) {
                let settled = shut && page.is_some_and(|page| page.complete && !page.outdated);
                let wait = failed.wait(now, settled, source);
                if failed.came >= came || (failed.at_ms..failed.at_ms + wait).contains(&now) {
                    return Some(instead(kept.as_ref(), &failed.reason));
                }
            }
            asked
                .is_same(tail.map_or(Read::Whole(wanted), Read::Tail), now, source)
                .then(|| page.map_or_else(|| Err(too_soon()), as_it_is))
        };
        if let Some(answer) = ready() {
            return answer;
        }
        let _reading = lock(&slot.reading);
        loop {
            if let Some(answer) = ready() {
                return answer;
            }
            let held = || lock(&slot.page).clone();
            let taken = {
                let now = (source.clock)();
                let (_, wanted) = planned(lock(&slot.page).as_ref(), now);
                let mut ledger = lock(&self.ledger);
                let failed = ledger
                    .of
                    .get(&key)
                    .and_then(|asked| asked.failure(wanted, source));
                let reason = failed.map(|failed| failed.reason.clone());
                if let Some(reason) = &reason
                    && !ledger.take(&key, now)
                {
                    drop(ledger);
                    return instead(held().as_ref(), reason);
                }
                reason.map(|_| now)
            };
            let give_back = |at: Option<i64>| {
                if let Some(at) = at {
                    lock(&self.ledger).give_back(at);
                }
            };
            let turn = match (source.turn)(&|| slot.urgency()) {
                Ok(turn) => turn,
                Err(reason) => {
                    give_back(taken);
                    return instead(held().as_ref(), &reason);
                }
            };
            let asked = (source.clock)();
            let (tail, wanted, page_count) = {
                let page = lock(&slot.page);
                let (tail, wanted) = planned(page.as_ref(), asked);
                (tail, wanted, page.as_ref().map_or(0, |page| page.count))
            };
            let (read, before) = {
                let mut ledger = lock(&self.ledger);
                let read = tail.map_or_else(
                    || {
                        // Decided only now: a longer reader may have come. A chart's bars stay as
                        // many as they were, though who asks now wants less.
                        let failed = ledger.of.get(&key).and_then(|asked| asked.failed.as_ref());
                        let allowed =
                            |n| failed.is_none_or(|f| f.from == 0 || !source.reaches(n, f.from));
                        Read::Whole(slot.wanted(allowed).max(wanted))
                    },
                    Read::Tail,
                );
                // A longer reader may have changed the duration while we waited in the queue.
                if ledger
                    .of
                    .get(&key)
                    .is_some_and(|last| last.is_same(read, asked, source))
                {
                    drop(ledger);
                    give_back(taken);
                    return instead(held().as_ref(), &too_soon());
                }
                if let Some(at) = taken {
                    ledger.give_back(at);
                    ledger.again.push_back(asked);
                }
                (read, ledger.sent(&key, read, asked))
            };
            let rows = match (source.read)(read, turn) {
                Ok(rows) => rows,
                Err(reason) => {
                    if !(source.was_sent)() {
                        give_back(taken.map(|_| asked));
                        // The failure may have been forgiven meanwhile.
                        if let Some(now) = lock(&self.ledger).of.get_mut(&key) {
                            (now.tail, now.whole) = (before.tail, before.whole);
                        }
                        return Err(reason);
                    }
                    // So short a window can lie where nothing traded.
                    if tail.is_some()
                        && is_no_data(&reason)
                        && let Some(page) = &mut *lock(&slot.page)
                        && !page.complete
                    {
                        page.outdated = true;
                    }
                    let mut ledger = lock(&self.ledger);
                    let asked = ledger.of.entry(key.clone()).or_default();
                    asked.failed(read, page_count, &reason, source);
                    // A longer read that failed for its length says nothing to who wants less.
                    continue;
                }
            };
            let answered = |count| {
                if let Some(asked) = lock(&self.ledger).of.get_mut(&key) {
                    asked.answered(count, source);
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
                    answered(page.count);
                    return as_it_is(page);
                }
                page.arrived(asked, length, grid, source);
                answered(page.count);
                return Ok((cut(&page.rows), Served::default()));
            }
            let Read::Whole(requested) = read else {
                unreachable!("a short read returned above")
            };
            answered(requested);
            let open = |bar: &Bar| bar.stamp.open_ms(grid);
            if rows.iter().all(|bar| open(bar).is_some())
                && rows.windows(2).all(|pair| open(&pair[0]) < open(&pair[1]))
            {
                let answer = cut(&rows);
                *lock(&slot.page) = Some(Page::new(
                    rows,
                    preview_epoch,
                    requested,
                    asked,
                    length,
                    grid,
                    source,
                ));
                self.bound(&key);
                return Ok((answer, Served::default()));
            }
            return Ok((cut(&rows), Served::default()));
        }
    }
}
