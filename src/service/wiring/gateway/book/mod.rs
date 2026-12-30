//! One off-thread owner for the planner's visible IBKR book requests. No panel
//! opens a stream. Dropping a reader releases only its market-data subscription.
mod decode;
#[cfg(test)]
mod tests;
mod wire;

use super::recovery::{ASK_TAKEN_AGAIN, COMPETING_SESSION};
use crate::model::book::*;
use crate::store::book::History;
use ibapi::market_data::realtime::{MarketDepths, TickLast, TickTypes};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) use wire::Access;

const COOLDOWN: Duration = Duration::from_secs(15);
const RETRY: Duration = Duration::from_secs(30);
const BATCH: usize = 512;
pub const MAX_DEPTH: usize = 3;
pub const MAX_TICKS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Gap,
    Lost,
    Refused(i32),
    Busy,
    Archive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    Quotes { odd: bool, volume: bool },
    Depth,
    Sales,
    Recent,
}

enum Event {
    Depth(MarketDepths),
    Quote(TickTypes),
    Tick(TickLast),
    History(Vec<TickLast>),
    Notice(i32, String),
}

impl Fault {
    /// A competing login affects every request. Record the pause before
    /// returning Lost, as that drops the entries and their individual timers.
    fn record_loss(self, retry: &mut Option<Instant>, now: Instant) -> bool {
        match self {
            Self::Refused(COMPETING_SESSION) => {
                *retry = Some(now + ASK_TAKEN_AGAIN);
                true
            }
            Self::Lost | Self::Refused(1100 | 1101 | 1102 | 2110) => true,
            _ => false,
        }
    }
}

type Reader = Box<dyn FnMut() -> Result<Option<Event>, Fault> + Send>;

trait Port {
    fn open(&mut self, c: &Contract, ask: Ask) -> Result<Reader, Fault>;
    fn connected(&self) -> bool;
    fn now(&self) -> Instant;
    fn end_session(&mut self) {}
    fn previous_ticks(&self) -> HashMap<i32, Instant> {
        HashMap::new()
    }
}

struct Feed {
    ask: Ask,
    read: Reader,
}

struct Entry {
    market: Arc<Market>,
    saved: u64,
    reading_sales: bool,
    quote: Option<Feed>,
    depth: Option<Feed>,
    ticks: Option<Feed>,
    /// A refusal must not turn into a resubscribe loop at the frame rate.
    retry: [Option<Instant>; 3],
}

impl Entry {
    fn new(c: Contract) -> Self {
        Self {
            market: Arc::new(Market::new(c)),
            saved: 0,
            reading_sales: false,
            quote: None,
            depth: None,
            ticks: None,
            retry: [None; 3],
        }
    }

    /// A depth-only panel needs neither the archive nor a ring of past prints.
    /// Restore the whole bounded window when it becomes visible again. Restoring
    /// only one page would silently change volume at price and option overlap.
    fn sales(&mut self, wanted: bool, history: &History) -> Result<(), Fault> {
        if wanted == self.reading_sales {
            return Ok(());
        }
        let c = &self.market.contract;
        let tape = if wanted {
            let end = history.newest(c).map_err(|_| Fault::Archive)?;
            let mut before = end.checked_add(1).ok_or(Fault::Archive)?;
            let mut rows = Vec::new();
            while before > 1 && rows.len() < PRINT_LIMIT {
                let page = history.older(c, before).map_err(|_| Fault::Archive)?;
                before = page.last().ok_or(Fault::Archive)?.id;
                rows.extend(page);
            }
            if rows.is_empty() {
                Tape::default()
            } else {
                Tape::restore(rows).ok_or(Fault::Archive)?
            }
        } else {
            Tape::default()
        };
        self.saved = tape.newest();
        self.reading_sales = wanted;
        let market = self.changed();
        market.tape = tape;
        market.sales_at = None;
        Ok(())
    }

    fn flush(&mut self, history: &mut History) -> Result<(), Fault> {
        let tape = &self.market.tape;
        if tape.newest() > self.saved {
            if tape.newest() - self.saved > tape.len() as u64 {
                return Err(Fault::Archive);
            }
            history
                .append(
                    &self.market.contract,
                    (self.saved + 1..=tape.newest()).filter_map(|i| tape.get(i)),
                )
                .map_err(|_| Fault::Archive)?;
            self.saved = tape.newest();
        }
        Ok(())
    }

    fn changed(&mut self) -> &mut Market {
        let m = Arc::make_mut(&mut self.market);
        m.revision = m.revision.wrapping_add(1);
        m
    }

    fn remove(&mut self, index: usize) {
        match index {
            0 => {
                self.quote = None;
                self.changed().quotes = Quotes::default();
            }
            1 => {
                self.depth = None;
                let m = self.changed();
                m.book.reset();
                m.depth_at = None;
                m.suppliers = Arc::default();
                m.additional = Arc::default();
                m.depth_feed = DepthFeed::Waiting;
            }
            _ => {
                self.ticks = None;
                self.changed().sales_feed = SalesFeed::Unavailable;
            }
        }
    }

    fn failed(&mut self, index: usize, why: Fault, now: Instant) {
        self.remove(index);
        let error = match why {
            Fault::Refused(code) => FeedError::Refused(code),
            _ => FeedError::Interrupted,
        };
        if index == 0 {
            self.changed().quote_error = Some(error);
        } else if index == 2 {
            self.changed().sales_error = Some(error);
        }
        if index == 1 {
            self.changed().depth_feed = match why {
                Fault::Refused(309) => DepthFeed::Full,
                Fault::Refused(354 | 10089 | 10092 | 10167 | 10186) => DepthFeed::NoPermission,
                _ => DepthFeed::Interrupted,
            };
        }
        self.retry[index] = Some(now + RETRY);
    }

    fn ready(&self, index: usize, now: Instant) -> bool {
        self.retry[index].is_none_or(|t| t <= now)
    }

    fn poll(&mut self, index: usize, at: i64) -> Result<bool, Fault> {
        for _ in 0..BATCH {
            let stream = match index {
                0 => &mut self.quote,
                1 => &mut self.depth,
                _ => &mut self.ticks,
            };
            let Some(feed) = stream else {
                return Ok(false);
            };
            let Some(event) = (feed.read)()? else {
                // A complete drain confirms unchanged prices. A partial
                // batch, depth update or sales tick cannot extend the quote.
                if index == 0
                    && self.market.quotes.mode == Mode::Live
                    && self.market.quotes.drained_at != Some(at)
                {
                    // No new market event or revision for an idle read.
                    Arc::make_mut(&mut self.market).quotes.drained_at = Some(at);
                }
                return Ok(false);
            };
            // Only the ordinary quote line can switch to delayed prices. A
            // refusal of another request cannot erase or relabel its siblings.
            if matches!(event, Event::Notice(10167, _)) && !matches!(feed.ask, Ask::Quotes { .. }) {
                return Err(Fault::Refused(10167));
            }
            let once = matches!(event, Event::History(_));
            decode::apply(self.changed(), event, at)?;
            if once {
                self.ticks = None;
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Priority is supplied by the demand planner. Coalesce the ladder, depth and
/// sales wishes for the same contract *before* consuming any of its grants.
fn plan(
    visible: &[(Contract, Wants)],
    mut lines: usize,
    depth_ready: impl Fn(&Contract) -> bool,
) -> Result<Vec<(Contract, Wants)>, Fault> {
    let mut union: Vec<(Contract, Wants)> = Vec::new();
    for (c, w) in visible {
        if !c.valid() || !w.quote {
            continue;
        }
        if let Some((k, old)) = union.iter_mut().find(|(k, _)| {
            k.conid == c.conid && k.exchange == c.exchange && k.currency == c.currency
        }) {
            // One archive cursor per qualified route. Never admit two independent
            // writers under inconsistent names, multipliers or security types.
            if k != c {
                return Err(Fault::Gap);
            }
            old.depth |= w.depth;
            old.sales |= w.sales;
            old.odd_lots |= w.odd_lots;
        } else {
            union.push((c.clone(), *w));
        }
    }
    // Until P10 a second line is charged for depth.
    let mut depth = 0;
    union.retain_mut(|(c, w)| {
        if lines == 0 {
            return false;
        }
        lines -= 1;
        if w.depth && depth < MAX_DEPTH && lines > 0 && depth_ready(c) {
            depth += 1;
            lines -= 1;
        } else {
            w.depth = false;
        }
        true
    });
    Ok(union)
}

struct Desk<P> {
    entries: HashMap<Contract, Entry>,
    port: P,
    history: History,
    ticks: HashMap<i32, Instant>,
    recent: HashMap<i32, Instant>,
    competing_until: Option<Instant>,
    /// On a failed commit we retain only unpublished rows, never the readers.
    retry_archive: bool,
}

impl<P: Port> Desk<P> {
    fn new(port: P, history: History) -> Self {
        Self {
            entries: HashMap::new(),
            ticks: port.previous_ticks(),
            port,
            history,
            retry_archive: false,
            recent: HashMap::new(),
            competing_until: None,
        }
    }

    /// Close all sibling reads on a session boundary, including failures while
    /// opening a new line. Release the scarce subscriptions even on a disk error.
    fn finish(&mut self, result: Result<(), Fault>) -> Result<(), Fault> {
        if result.is_err() {
            self.entries.retain(|_, e| {
                if e.market.tape.newest() == e.saved {
                    return false;
                }
                e.quote = None;
                e.depth = None;
                e.ticks = None;
                true
            });
            self.retry_archive = !self.entries.is_empty();
        }
        if result.is_err() || self.entries.is_empty() {
            self.port.end_session();
        }
        result
    }

    fn begin(&mut self) -> Result<(), Fault> {
        if self.retry_archive {
            for e in self.entries.values_mut() {
                e.flush(&mut self.history)?;
            }
            self.entries.clear();
            self.retry_archive = false;
        }
        if self
            .competing_until
            .is_some_and(|until| self.port.now() < until)
            || !self.entries.is_empty() && !self.port.connected()
        {
            return Err(Fault::Lost);
        }
        Ok(())
    }

    fn reconcile(
        &mut self,
        visible: &[(Contract, Wants)],
        lines: usize,
        at: i64,
    ) -> Result<(), Fault> {
        let result = self
            .begin()
            .and_then(|()| self.allocate(visible, lines, at));
        self.finish(result)
    }

    fn allocate(
        &mut self,
        visible: &[(Contract, Wants)],
        lines: usize,
        at: i64,
    ) -> Result<(), Fault> {
        let now = self.port.now();
        self.ticks.retain(|_, t| *t > now);
        self.recent.retain(|_, t| *t > now);
        let wanted = plan(visible, lines, |c| {
            self.entries.get(c).is_none_or(|e| e.ready(1, now))
        })?;
        let mut waiting = HashSet::new();
        let mut starting = HashSet::new();
        let mut live = HashSet::new();
        for (c, w) in &wanted {
            if w.sales
                && !matches!(c.product, Product::Option { .. })
                && live.len() < MAX_TICKS
                && self.entries.get(c).is_none_or(|e| e.ready(2, now))
            {
                // A cooling symbol cannot take a working stream away from a
                // lower-priority window. Reconsider it when it can really open.
                let running = self.entries.get(c).is_some_and(|e| e.ticks.is_some());
                if !running && (self.ticks.contains_key(&c.conid) || !starting.insert(c.conid)) {
                    waiting.insert(c.clone());
                } else {
                    live.insert(c.clone());
                }
            }
        }
        // Retire before opening replacements, even on a priority change.
        self.entries.retain(|c, e| {
            let Some((_, w)) = wanted.iter().find(|(k, _)| k == c) else {
                return false;
            };
            if !w.depth && e.depth.is_some() {
                e.remove(1);
            }
            if !w.sales
                || (!live.contains(c) && e.ticks.as_ref().is_some_and(|s| s.ask == Ask::Sales))
            {
                if e.ticks.is_some() || e.market.sales_feed != SalesFeed::Unavailable {
                    e.remove(2);
                }
            }
            true
        });
        for (c, w) in wanted {
            let e = self
                .entries
                .entry(c.clone())
                .or_insert_with(|| Entry::new(c.clone()));
            e.sales(w.sales, &self.history)?;
            let mut volume = false;
            if w.sales && e.ticks.is_none() {
                // Keep the reason while RTVolume replaces a failed tick stream.
                // A fresh allocation can be limited by capacity instead.
                if e.market.sales_error.is_some() && e.ready(2, now) {
                    e.changed().sales_error = None;
                }
                let option = matches!(c.product, Product::Option { .. });
                if !option && !live.contains(&c) && !waiting.contains(&c) {
                    volume = true;
                    if e.market.sales_feed != SalesFeed::Volume {
                        e.changed().sales_feed = SalesFeed::Volume;
                    }
                } else if e.ready(2, now) {
                    let cooldown = if option {
                        &mut self.recent
                    } else {
                        &mut self.ticks
                    };
                    if let Some(until) = cooldown.get(&c.conid) {
                        if option {
                            if e.market.sales_feed != SalesFeed::Options {
                                e.changed().sales_feed = SalesFeed::Options;
                            }
                        } else if !matches!(e.market.sales_feed, SalesFeed::Cooldown { .. }) {
                            e.changed().sales_feed = SalesFeed::Cooldown {
                                until: at.saturating_add(
                                    until.saturating_duration_since(now).as_millis() as i64,
                                ),
                            };
                        }
                    } else {
                        let ask = if option { Ask::Recent } else { Ask::Sales };
                        let result = self.port.open(&c, ask);
                        cooldown.insert(c.conid, self.port.now() + COOLDOWN);
                        match result {
                            Ok(read) => {
                                e.ticks = Some(Feed { ask, read });
                                e.changed().sales_feed = if option {
                                    SalesFeed::Options
                                } else {
                                    SalesFeed::Live
                                };
                            }
                            Err(f) if f.record_loss(&mut self.competing_until, self.port.now()) => {
                                return Err(Fault::Lost);
                            }
                            Err(f) => e.failed(2, f, now),
                        }
                    }
                }
            }
            let ask = Ask::Quotes {
                odd: w.odd_lots && matches!(c.product, Product::Stock(_)),
                volume,
            };
            if e.quote.as_ref().is_some_and(|s| s.ask != ask) {
                e.remove(0);
            }
            if e.quote.is_none() && e.ready(0, now) {
                match self.port.open(&c, ask) {
                    Ok(read) => {
                        e.quote = Some(Feed { ask, read });
                        e.changed().quote_error = None;
                    }
                    Err(f) if f.record_loss(&mut self.competing_until, self.port.now()) => {
                        return Err(Fault::Lost);
                    }
                    Err(f) => e.failed(0, f, now),
                }
            }
            if !w.depth {
                if e.ready(1, now)
                    && e.market.depth_feed != DepthFeed::Full
                    && visible.iter().any(|(k, w)| k == &c && w.depth)
                {
                    e.changed().depth_feed = DepthFeed::Full;
                }
            } else if e.depth.is_none() && e.ready(1, now) {
                match self.port.open(&c, Ask::Depth) {
                    Ok(read) => {
                        e.depth = Some(Feed {
                            ask: Ask::Depth,
                            read,
                        });
                        e.changed().depth_feed = DepthFeed::Waiting;
                    }
                    Err(f) if f.record_loss(&mut self.competing_until, self.port.now()) => {
                        return Err(Fault::Lost);
                    }
                    Err(f) => e.failed(1, f, now),
                }
            }
        }
        Ok(())
    }

    fn poll(&mut self, at: i64) -> Result<(), Fault> {
        let result = self.begin().and_then(|()| self.drain(at));
        self.finish(result)
    }

    fn drain(&mut self, at: i64) -> Result<(), Fault> {
        let mut lost = false;
        for e in self.entries.values_mut() {
            let mut pending = false;
            for i in 0..3 {
                match e.poll(i, at) {
                    Ok(more) => pending |= more,
                    Err(f) => {
                        let now = self.port.now();
                        lost |= f.record_loss(&mut self.competing_until, now);
                        e.failed(i, f, now);
                    }
                }
            }
            if e.market.catching_up != pending {
                e.changed().catching_up = pending;
            }
            e.flush(&mut self.history)?;
        }
        if lost || !self.entries.is_empty() && !self.port.connected() {
            return Err(Fault::Lost);
        }
        Ok(())
    }
}

/// Use on a worker. Hold the last published Arc on loss and mark the panel
/// Lost. Visibility is the union across windows, in planner order.
pub struct Books(Desk<wire::Gateway>);

impl Books {
    pub fn new(history: History) -> Result<Self, Fault> {
        Ok(Self(Desk::new(wire::Gateway::acquire()?, history)))
    }

    pub fn update(
        &mut self,
        visible: &[(Contract, Wants)],
        lines: usize,
        at_ms: i64,
    ) -> Result<(), Fault> {
        self.0.reconcile(visible, lines, at_ms)?;
        self.0.poll(at_ms)
    }

    /// Schedule the next worker drain immediately after a full batch.
    pub fn pending(&self) -> bool {
        self.0.entries.values().any(|e| e.market.catching_up)
    }

    pub fn snapshot(&self, c: &Contract) -> Option<Arc<Market>> {
        if self.0.retry_archive {
            return None;
        }
        self.0.entries.get(c).map(|e| e.market.clone())
    }

    pub fn older(&self, c: &Contract, before: u64) -> Result<Vec<Print>, Fault> {
        self.0.history.older(c, before).map_err(|_| Fault::Archive)
    }
}
