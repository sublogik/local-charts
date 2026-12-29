//! On-demand equity screens. One coordinator per screen, a single scanner subscription
//! per pass, and bounded historical requests. The chart's live streams are untouched.
use super::notify::Notify;
use super::work_queue::{self, Pending};
use super::{fetch_candles, wiring};
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::session::{self, SessionMode};
use local_charts_market_core::screener::{
    Candidate, Extended, Filters, Interval, Metric, Metrics, MovingAverages, Preset, Row,
};
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
mod financial;
pub mod levels;
pub mod local;

#[cfg(test)]
mod tests;

const DAY: i64 = 86_400_000;
const DEFAULT_DAILY_DAYS: i64 = 425;
const DEFAULT_DAILY_BARS: usize = Metrics::SHORT_DAILY_BARS;
pub const LIMIT: usize = 50;

// The reservation follows the worker, not the tab. Closing a tab while
// Gateway is finishing a historical response must not start a second pass.
static IB_SCAN: AtomicBool = AtomicBool::new(false);

struct Pass(Option<&'static AtomicBool>);
impl Pass {
    fn take(source: DataSource, busy: &'static AtomicBool) -> Option<Self> {
        if source != DataSource::Ibkr {
            return Some(Self(None));
        }
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(Some(busy)))
    }
}
impl Drop for Pass {
    fn drop(&mut self) {
        if let Some(busy) = self.0 {
            busy.store(false, Ordering::Release);
        }
    }
}

/// A pass is either a scan on the user's Gateway or a local list on one explicit source.
#[derive(Clone)]
pub enum Universe {
    UsStocks,
    Symbols(DataSource, Vec<Candidate>),
}

impl Universe {
    fn source(&self) -> DataSource {
        match self {
            Self::UsStocks => DataSource::Ibkr,
            Self::Symbols(source, _) => *source,
        }
    }
}

#[derive(Clone)]
pub struct Screen {
    pub preset: Preset,
    pub filters: Filters,
    pub universe: Universe,
    pub extended: bool,
}

#[derive(Clone, Default)]
pub struct Progress {
    revision: usize,
    pub total: usize,
    pub checked: usize,
    pub unavailable: usize,
    pub missing_extended: usize,
    pub missing_financials: usize,
    pub pending_averages: usize,
    /// Only a definitively failed rule counts as an exit. A missing quote,
    /// absent field or symbol outside a broker shortlist is never a rejection.
    pub rejected: BTreeSet<String>,
    pub unresolved: Vec<String>,
    pub completed: bool,
    pub rows: Vec<Row>,
    pub error: Option<Failure>,
    pub stamp: i64,
}

enum Unresolved {
    History,
    Extended,
    Financial,
    Provider(ProviderError),
}

impl From<ProviderError> for Unresolved {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

#[derive(Clone)]
pub enum Failure {
    MissingContact,
    Gateway(String),
    Provider(ProviderError),
    Interrupted,
}

pub struct Job {
    pending: Pending<()>,
    stopped: Arc<AtomicBool>,
    updates: Arc<Mutex<Progress>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

impl Job {
    /// Report new rows without re-cloning a table on each pointer movement.
    pub fn poll(&mut self, into: &mut Progress) -> bool {
        let mut lost = false;
        let done = self.pending.poll_or(|| lost = true).is_some();
        let latest = lock(&self.updates);
        if done || latest.revision != into.revision || latest.total != into.total {
            into.clone_from(&latest);
        }
        if lost {
            into.error = Some(Failure::Interrupted);
        }
        done
    }
}

/// A scan a test runs by hand, for what holds the [`Job`].
#[cfg(test)]
pub(crate) struct FakeScan {
    stopped: Arc<AtomicBool>,
    updates: Arc<Mutex<Progress>>,
    end: std::sync::mpsc::Sender<()>,
}

#[cfg(test)]
impl FakeScan {
    pub(crate) fn start() -> (Self, Job) {
        let (end, ended) = std::sync::mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let updates = Arc::new(Mutex::new(Progress::default()));
        let job = Job {
            pending: work_queue::SNAPSHOTS.start(None, move || {
                let _ = ended.recv();
            }),
            stopped: Arc::clone(&stopped),
            updates: Arc::clone(&updates),
        };
        let scan = Self {
            stopped,
            updates,
            end,
        };
        (scan, job)
    }

    pub(crate) fn report(&self, rows: Vec<Row>, total: usize) {
        let mut now = lock(&self.updates);
        now.revision += 1;
        now.checked = rows.len();
        now.total = total;
        now.stamp = 1_797_987_600_000;
        now.rows = rows;
    }

    pub(crate) fn finish(&self) {
        lock(&self.updates).completed = true;
        let _ = self.end.send(());
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
}

type Samples = HashMap<(DataSource, String, bool), (i64, Arc<Vec<Kline>>)>;

/// Retain only recent bars in memory for fast threshold changes. Each provider
/// gets a separate key. Do not freeze a stale screen by extending the TTL on hits.
#[derive(Clone, Default)]
pub struct Cache(Arc<Mutex<Samples>>);

impl Cache {
    pub fn start(&self, screen: Screen, notify: Notify) -> Option<Job> {
        let stopped = Arc::new(AtomicBool::new(false));
        let updates = Arc::new(Mutex::new(Progress::default()));
        let source = screen.universe.source();
        let reservation = Pass::take(source, &IB_SCAN)?;
        let state = Run {
            screen,
            stopped: stopped.clone(),
            updates: updates.clone(),
            cache: self.clone(),
            now: crate::clock::now_ms(),
            notify: notify.clone(),
        };
        let pending = work_queue::start_background_for(source, Some(notify), move || {
            let _reservation = reservation;
            state.execute()
        });
        Some(Job {
            pending,
            updates,
            stopped,
        })
    }

    fn bars(
        &self,
        stock: &VenueSymbol,
        extended: bool,
        now: i64,
    ) -> Result<Arc<Vec<Kline>>, ProviderError> {
        let key = (stock.source(), stock.as_str().to_owned(), extended);
        let held = lock(&self.0).get(&key).cloned();
        if let Some((stamp, rows)) = held
            && (0..60_000).contains(&(now - stamp))
            && (!extended || same_extended_session(stamp, now))
        {
            return Ok(rows);
        }
        // "Between" is deliberate. A latest request to Gateway opens a streaming chart.
        let (tf, days, max) = if extended {
            (Timeframe::MINUTE_15, 25, 896)
        } else {
            (Timeframe::DAY_1, DEFAULT_DAILY_DAYS, DEFAULT_DAILY_BARS)
        };
        let hours = if extended {
            SessionMode::Extended
        } else {
            SessionMode::Regular
        };
        let market = stock.clone().in_session(hours);
        if market.session() != hours {
            return Err(ProviderError::unsupported(stock.source(), tf));
        }
        let request = CandleRequest::between(&market, tf, now - days * DAY, now + 1, max);
        let rows = Arc::new(fetch_candles(&request)?);
        if !rows.is_empty() {
            let mut map = lock(&self.0);
            map.retain(|_, (stamp, _)| (0..60_000).contains(&(now - *stamp)));
            if map.len() >= LIMIT * 2 {
                let oldest = map
                    .iter()
                    .min_by_key(|(_, (stamp, _))| *stamp)
                    .map(|(k, _)| k.clone());
                if let Some(oldest) = oldest {
                    map.remove(&oldest);
                }
            }
            map.insert(key, (now, rows.clone()));
        }
        Ok(rows)
    }
}

/// Runs `work` on this thread and on as many more as make `workers`, each as urgent as this one.
fn side_by_side(workers: usize, work: impl Fn() + Sync) {
    let inherit = work_queue::pass_on_budget_leave();
    std::thread::scope(|scope| {
        for _ in 1..workers {
            scope.spawn(|| {
                inherit();
                work();
            });
        }
        work();
    });
}

struct Run {
    screen: Screen,
    cache: Cache,
    stopped: Arc<AtomicBool>,
    updates: Arc<Mutex<Progress>>,
    now: i64,
    notify: Notify,
}

impl Run {
    fn active(&self) -> bool {
        !self.stopped.load(Ordering::Relaxed)
    }

    fn execute(self) {
        if !self.active() {
            return;
        }
        if self
            .screen
            .filters
            .active(self.screen.preset)
            .any(|(id, _)| id.financial())
            && crate::service::fundamentals::for_screen().is_none()
        {
            lock(&self.updates).error = Some(Failure::MissingContact);
            return;
        }
        let stocks = match &self.screen.universe {
            Universe::UsStocks => {
                match wiring::gateway().stock_scan(self.screen.preset, self.screen.filters.clone())
                {
                    Ok(list) => list,
                    Err(e) => {
                        lock(&self.updates).error = Some(Failure::Gateway(e.to_string()));
                        return;
                    }
                }
            }
            Universe::Symbols(_, list) => list.clone(),
        };
        {
            let mut state = lock(&self.updates);
            state.total = stocks.len();
            state.stamp = self.now;
        }
        self.notify.notify();
        // The Gateway paces the sending of history requests on its single connection.
        // Allow up to two answers to overlap, without adding clients or making a second
        // subscription. HTTP sources keep their existing budget and run sequentially.
        let workers = if self.screen.universe.source() == DataSource::Ibkr {
            2.min(stocks.len())
        } else {
            1
        };
        let queue = Mutex::new(std::collections::VecDeque::from(stocks));
        let consume = || {
            while self.active() {
                let Some(stock) = lock(&queue).pop_front() else {
                    break;
                };
                let ticker = stock.ticker.clone();
                let sample = self.evaluate(stock);
                let hit = {
                    let mut state = lock(&self.updates);
                    state.checked += 1;
                    state.revision += 1;
                    match sample {
                        Ok(Some(row)) => {
                            let index = state.rows.len();
                            state.rows.push(row.clone());
                            state.pending_averages += 1;
                            Some((index, row))
                        }
                        Ok(None) => {
                            state.rejected.insert(ticker);
                            None
                        }
                        Err(reason) => {
                            state.unavailable += 1;
                            state.unresolved.push(ticker);
                            match reason {
                                Unresolved::History => {}
                                Unresolved::Financial => state.missing_financials += 1,
                                Unresolved::Extended => state.missing_extended += 1,
                                Unresolved::Provider(e) => {
                                    let stop = stop_on(&e);
                                    if stop || state.error.is_none() {
                                        state.error = Some(Failure::Provider(e));
                                    }
                                    if stop {
                                        self.stopped.store(true, Ordering::Relaxed);
                                    }
                                }
                            }
                            None
                        }
                    }
                };
                self.notify.notify();
                if let Some((index, row)) = hit
                    && self.active()
                {
                    self.enrich(index, row);
                }
            }
        };
        side_by_side(workers, consume);
        // Only matches need older closes. Finish the basic results first so
        // deeper histories cannot keep other candidates off screen.
        let hits = lock(&self.updates).rows.len();
        for index in 0..hits {
            if !self.active() {
                break;
            }
            let (ticker, known) = {
                let state = lock(&self.updates);
                let row = &state.rows[index];
                (row.stock.ticker.clone(), row.data.averages)
            };
            let source = self.screen.universe.source();
            let sample = lock(&self.cache.0)
                .get(&(source, ticker.clone(), false))
                .map(|(_, bars)| Arc::clone(bars))
                .unwrap_or_default();
            let more = levels::obtain(source, &ticker, self.now, Some(known), &sample);
            {
                let mut state = lock(&self.updates);
                state.pending_averages -= 1;
                state.revision += 1;
                match more {
                    Ok(all) => {
                        let data = &mut state.rows[index].data;
                        data.averages = all;
                        if let Some(prices) = levels::anchors(source, &ticker, data.day) {
                            data.performance.merge(prices);
                        }
                    }
                    Err(e) if stop_on(&e) => {
                        state.error = Some(Failure::Provider(e));
                        self.stopped.store(true, Ordering::Relaxed);
                    }
                    // Partial history leaves only the unavailable cells blank.
                    Err(_) => {}
                }
            }
            self.notify.notify();
        }
        // Only compare complete passes. Per-symbol missing fields may be
        // compared separately, but a refused or cancelled scan has no baseline.
        if self.active() {
            let mut state = lock(&self.updates);
            state.completed = state.checked == state.total;
            state.unresolved.sort_unstable();
        }
    }

    fn evaluate(&self, stock: Candidate) -> Result<Option<Row>, Unresolved> {
        let source = self.screen.universe.source();
        let market = VenueSymbol::new(source, &stock.ticker);
        let preset = self.screen.preset;
        let filters = &self.screen.filters;
        let bars = self.cache.bars(&market, false, self.now)?;
        let Some(mut data) = Metrics::for_screen(&bars, preset, filters) else {
            return Err(ProviderError::new(source, ErrorKind::NoData).into());
        };
        if data.day < last_closed_day(self.now) || data.day > session::local_day(self.now) {
            return Err(ProviderError::new(source, ErrorKind::NoData).into());
        }
        if !self.active() {
            return Err(Unresolved::History);
        }
        if !filters
            .price_verdict(preset, &data, stock.cap, true)
            .ok_or(Unresolved::History)?
        {
            return Ok(None);
        }
        // Only a longer study which survived the inexpensive conditions can
        // request more history. The same response supplies the 12 MA columns.
        let longer = long_history(preset, filters);
        if let Some(years) = longer {
            if filters.has_average_filter(preset)
                && filters.average_verdict(preset, &data) == Some(false)
            {
                return Ok(None);
            }
            let full = levels::merge_sample(
                levels::history(source, &stock.ticker, self.now, years)?,
                &bars,
            );
            let recent = data.averages;
            data.extend_history(&full, preset, filters)
                .ok_or_else(|| ProviderError::new(source, ErrorKind::NoData))?;
            data.averages = levels::save(source, &stock.ticker, self.now, Some(recent), &full)?;
        }
        if !self.active() {
            return Err(Unresolved::History);
        }
        if !filters
            .price_verdict(preset, &data, stock.cap, false)
            .ok_or(Unresolved::History)?
        {
            return Ok(None);
        }
        if filters.has_average_filter(preset)
            && !resolve_averages(filters, preset, &mut data, longer.is_some(), |known| {
                levels::obtain(source, &stock.ticker, self.now, Some(known), &bars)
            })?
        {
            return Ok(None);
        }
        if filters.active(preset).any(|(id, _)| id.financial())
            && !self
                .financial_match(&stock.ticker, &mut data)
                .ok_or(Unresolved::Financial)?
        {
            return Ok(None);
        }
        let mut extended = Extended::default();
        if filters.active(preset).any(|(id, _)| id.extended()) {
            if !self.active() {
                return Err(Unresolved::Extended);
            }
            let bars = self.cache.bars(&market, true, self.now)?;
            extended = Extended::calculate(&bars, &data, self.now);
            if !filters
                .extended_verdict(preset, &extended)
                .ok_or(Unresolved::Extended)?
            {
                return Ok(None);
            }
        }
        Ok(Some(Row {
            stock,
            data,
            extended,
        }))
    }

    // Publish daily hits immediately. The table sorts in the view, so the source index
    // stays valid even if the user changes the heading or filters the visible rows.
    fn enrich(&self, index: usize, mut row: Row) {
        let source = self.screen.universe.source();
        if self.screen.extended && row.extended.day.is_none() {
            let market = VenueSymbol::new(source, &row.stock.ticker);
            match self.cache.bars(&market, true, self.now) {
                Ok(bars) => row.extended = Extended::calculate(&bars, &row.data, self.now),
                Err(error) if stop_on(&error) => {
                    self.stopped.store(true, Ordering::Relaxed);
                    lock(&self.updates).error = Some(Failure::Provider(error));
                }
                Err(_) => {}
            }
        }
        if source == DataSource::Ibkr && self.active() {
            row.stock.name = wiring::gateway()
                .stock_name(&row.stock.ticker)
                .unwrap_or_default();
        }
        {
            let mut state = lock(&self.updates);
            if self.screen.extended && row.extended.day.is_none() {
                state.missing_extended += 1;
            }
            state.rows[index] = row;
            state.revision += 1;
        }
        self.notify.notify();
    }
}

/// A daily match can decide an Any or At least group without a monthly history.
/// Optional level enrichment runs after the hit is visible. Never let its
/// unavailability turn a proven match (or a proven rejection) into a missing row.
fn resolve_averages(
    filters: &Filters,
    preset: Preset,
    data: &mut Metrics,
    already_extended: bool,
    obtain: impl FnOnce(MovingAverages) -> Result<MovingAverages, ProviderError>,
) -> Result<bool, Unresolved> {
    if let Some(known) = filters.average_verdict(preset, data) {
        return Ok(known);
    }
    if already_extended || !filters.needs_long_averages(preset) {
        return Err(Unresolved::History);
    }
    data.averages = obtain(data.averages)?;
    filters
        .average_verdict(preset, data)
        .ok_or(Unresolved::History)
}

fn long_history(p: Preset, filters: &Filters) -> Option<i64> {
    filters
        .active(p)
        .filter_map(|(id, r)| {
            if id.months() {
                let max = if r.interval == Interval::Week { 52 } else { 12 };
                return (r.period > max).then_some(18);
            }
            let available = match r.interval {
                Interval::Day => DEFAULT_DAILY_BARS,
                Interval::Week => 52,
                Interval::Month => 12,
            };
            let need = id.required_bars(r.period);
            (need > available).then_some(if need > 210 && r.interval == Interval::Month {
                25
            } else {
                18
            })
        })
        .max()
}
fn stop_on(error: &ProviderError) -> bool {
    matches!(
        error.kind,
        ErrorKind::RateLimited
            | ErrorKind::Blocked
            | ErrorKind::Unauthorized
            | ErrorKind::MissingKey
            | ErrorKind::NoTimeRange
    )
}

fn same_extended_session(earlier: i64, now: i64) -> bool {
    let day = session::local_day(now);
    let pre = session::local_instant(day, session::PRE_MARKET_MS);
    session::local_day(earlier) == day && (earlier < pre) == (now < pre)
}

fn last_closed_day(now: i64) -> i64 {
    let mut day = session::local_day(now);
    // Daily histories can arrive a little after the exchange closes.
    if now < session::close_ms(day) + 15 * 60_000 {
        day -= 1;
    }
    while !session::is_trading_day(day) {
        day -= 1;
    }
    day
}
