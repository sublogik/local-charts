//! History and the newest bars.
//!
//! A chart's newest bars come from one `keepUpToDate` request per chart and bar size, kept while
//! the chart asks for them: the first ask sends it and waits for the bars, later asks (every few
//! seconds) are answered from what it has streamed since. Older pages are one request each, ending
//! where the chart's oldest bar begins.

use super::pacing::{Ask, Slot, kept_limit, open_limit};
use super::{Kind, Request, TwsGateway, continuous, daily, wire_error};
use crate::service::work_queue::{self, Urgency};
use ibapi::contracts::{Contract, SecurityType};
use ibapi::market_data::TradingHours;
use ibapi::market_data::historical::{
    BarSize, BarTimestamp, HistoricalDataFrame, ToDuration, WhatToShow,
};
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::{
    Bar, BarFeed, BarFeeds, BarsRequest, Error, Stamp, ticker,
};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::option;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{Timeframe, VenueSymbol};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use time::OffsetDateTime;

/// Seconds of a regular US session: 09:30 to 16:00.
const SESSION_SECONDS: u64 = 23_400;
/// The longest the program lets a request be said in days.
const MOST_DAYS: u64 = 365;
/// Gateway's Max API Backfill Years. A 50,000-bar daily request otherwise
/// rounds to 200 years (209 for dividend-adjusted history) and is rejected.
const MOST_YEARS: usize = 199;
/// Days since 1970 of the Julian day number 0 offset.
const JULIAN_DAY_OF_EPOCH: i64 = 2_440_588;
/// Everything of an OCC symbol after its root: `261218C00200000`.
const OCC_TAIL: usize = 15;
/// How many times further back an option is asked: a thin contract has bars missing, and a page
/// short of its count is taken for the start of the history.
const OPTION_REACH: usize = 3;
/// How long the first answer of a request may take.
const FIRST_ANSWER_WITHIN: Duration = Duration::from_secs(15);
/// The same of a page of days that ends at a date: decades of them took a real Gateway 17 seconds
/// (measured 2026-12-29), where the same days up to now took one.
const FIRST_DATED_DAYS_WITHIN: Duration = Duration::from_secs(45);
/// The same of a continuous future's bars, whose whole window cannot be asked for in pages.
const FIRST_CONTINUOUS_WITHIN: Duration = FIRST_DATED_DAYS_WITHIN;
/// The same on the overnight venue. It answers a few requests at a time, so the last of eight
/// charts waits for the others; giving up sooner loses its place and asks for everything again.
const FIRST_NIGHT_WITHIN: Duration = Duration::from_secs(45);
/// How long a kept request stays when no chart asks for it.
const KEPT_IDLE: Duration = Duration::from_secs(45);
/// How long a kept request may say nothing while the market is open before it is asked again. The
/// program updates one every five seconds, traded or not; without real-time permission it sends
/// the first bars and then nothing, not even an error.
const QUIET: Duration = Duration::from_secs(60);
/// How many requests a silent stream sends after a close for its closing bar, [`QUIET`] or more
/// apart, when they fail.
const CLOSING_TRIES: u32 = 3;
/// Sessions in a year, at the least. A year holds about nine holidays, so counting five days of
/// every seven comes short of a long page, which reads as the start of the history.
const YEAR_OF_SESSIONS: usize = 250;
/// How many days a page may hold before that matters.
pub(super) const FEW_DAYS: usize = 2_000;
/// Not a refusal, though it comes as an error: the program names another series than the one asked
/// for (AGGTRADES for a cryptocurrency's TRADES) and then sends its bars.
const OTHER_SERIES: i32 = 10_299;

/// When a kept request that says nothing is given up on.
#[derive(Clone, Copy)]
pub(super) struct Patience {
    pub(super) quiet: Duration,
    pub(super) idle: Duration,
    /// How long a price may take to arrive.
    pub(super) price: Duration,
    pub(super) now_ms: fn() -> i64,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            quiet: QUIET,
            idle: KEPT_IDLE,
            price: super::lookup::PRICE_WITHIN,
            now_ms: super::lookup::now_ms,
        }
    }
}

impl Patience {
    /// Whether a stream misses bars and may be asked for again. One whose bars are of before the
    /// close does until an answer that was asked for after it, for [`CLOSING_TRIES`] requests.
    fn lost(self, ticker: &str, word: Word, feed: BarFeed) -> bool {
        word.tried.elapsed() >= self.quiet
            && (is_trading_now(ticker, feed, (self.now_ms)())
                || (word.failed < CLOSING_TRIES && is_trading_now(ticker, feed, word.current_ms)))
    }
}

/// Whether `ticker` is trading on `feed` at `now_ms`. Qualified non-US listings follow their own
/// exchange schedule or grid rather than New York hours; US shares and options keep the regular,
/// extended (`Hours23`), and overnight (`Hours24` outside `Hours23`) sessions.
pub(in crate::service::wiring) fn is_trading_now(ticker: &str, feed: BarFeed, now_ms: i64) -> bool {
    if let Some(listing) = local_charts_market_core::market::ibkr_listing::parse(ticker) {
        use local_charts_market_core::market::ibkr_listing::Kind;
        match listing.kind {
            Kind::Crypto => return true,
            Kind::Future | Kind::ContinuousFuture | Kind::Forex | Kind::Commodity => {
                return listing.grid().is_market_open(now_ms);
            }
            Kind::Index => {
                if let Some(schedule) = listing.schedule() {
                    return schedule.is_open(now_ms);
                }
                return listing.grid().is_market_open(now_ms);
            }
            _ => {
                if let Some(schedule) = listing.schedule() {
                    return schedule.is_open(now_ms);
                }
                if listing.grid() == local_charts_market_core::market::bucket::Grid::Toronto {
                    return local_charts_market_core::market::bucket::Grid::Toronto
                        .is_trading(now_ms);
                }
                // Sydney and Auckland open on Monday while it is Sunday in UTC. Their time in
                // winter is enough to name the day of every session.
                let ahead = match listing.currency {
                    "AUD" => 10,
                    "NZD" => 12,
                    _ => 0,
                };
                return local_charts_market_core::market::session::is_weekday(
                    (now_ms + ahead * 3_600_000).div_euclid(86_400_000),
                );
            }
        }
    }
    let exchange = SessionMode::Hours23.grid().is_trading(now_ms);
    match feed {
        BarFeed::Regular
        | BarFeed::AdjustedLast
        | BarFeed::FuturesSettlement
        | BarFeed::ContinuousBackAdjustedSettlement => {
            SessionMode::Regular.grid().is_trading(now_ms)
        }
        BarFeed::Extended | BarFeed::ContinuousBackAdjusted => exchange,
        BarFeed::Overnight => !exchange && SessionMode::Hours24.grid().is_trading(now_ms),
    }
}

pub(super) type LiveKey = (String, Timeframe, BarFeed);

impl TwsGateway {
    /// Last update on a feed the chart actually reads. A different session can
    /// be trading even when this one is silent.
    pub(crate) fn bars_updated(&self, market: &VenueSymbol, length: Timeframe) -> Option<i64> {
        let id = market.as_str();
        let feeds = BarFeeds::for_market(market, length);
        let ticker = ticker(id);
        lock(&self.live)
            .iter()
            .filter(|((held, of, feed), _)| {
                *held == ticker
                    && *of == length
                    && (*feed == feeds.primary || Some(*feed) == feeds.night)
            })
            .filter_map(|(_, live)| {
                let word = lock(&live.word);
                word.from_update.then_some(word.current_ms)
            })
            .max()
    }

    /// How many more markets can be followed before one that is followed now is given up.
    pub(crate) fn room(&self) -> usize {
        let cap = kept_limit(super::config::current().reserved_lines());
        cap.saturating_sub(lock(&self.live).len().max(self.lines.open()))
    }
}

/// What a stream last had from the program, and how it was asked since.
#[derive(Clone, Copy)]
struct Word {
    /// When its bars were current: as the last update came, or as the request went out that they
    /// answer, which can be on the other side of a close.
    current_ms: i64,
    /// Phone freshness counts only live updates, never the initial snapshot.
    from_update: bool,
    /// When the program last sent a bar.
    heard: Instant,
    /// The same, or when it last could not be asked again.
    tried: Instant,
    /// Clock time (epoch ms) of the last failed attempt, so a failed closed→open snapshot upgrade
    /// observes `patience.quiet` backoff instead of retrying on every poll.
    tried_ms: Option<i64>,
    /// The requests that failed since the market shut.
    failed: u32,
}

/// The newest bars of one chart, current while a thread reads the program's updates into them.
pub(super) struct Live {
    /// The beginning of the opening request, not the time its reply arrived.
    pub(super) opened: Instant,
    owner_stamp: super::Stamp,
    bars: std::sync::Mutex<BTreeMap<i64, Bar>>,
    /// How many bars the first answer held at most: a chart asking for more asks again.
    held: usize,
    feed: BarFeed,
    /// Only US equities apply the `Hours23`/`Hours24` weekend filter inside `put`.
    is_us_equity: bool,
    /// Snapshot-only cache entry created for closed-market or fallback option charts (no live
    /// `keepUpToDate` subscription). Auto-upgrades to a live stream once trading resumes.
    snapshot_only: bool,
    touched: std::sync::Mutex<Instant>,
    word: std::sync::Mutex<Word>,
    now_ms: fn() -> i64,
    stopped: AtomicBool,
    /// Shared subscription handle so `stop()` sends the TWS cancel frame and wakes `next_timeout`
    /// immediately without polling at a short interval.
    cancel:
        std::sync::Mutex<Option<Arc<ibapi::client::blocking::Subscription<HistoricalDataFrame>>>>,
}

impl Live {
    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(sub) = lock(&self.cancel).take() {
            sub.cancel();
        }
    }

    fn touch(&self) {
        *lock(&self.touched) = Instant::now();
    }

    /// Makes the last ask for these bars `by` older, so that a test need not wait for it to be.
    #[cfg(test)]
    pub(super) fn age(&self, by: Duration) {
        let mut touched = lock(&self.touched);
        *touched = touched.checked_sub(by).unwrap();
    }

    /// The same of the last bar the program sent.
    #[cfg(test)]
    pub(super) fn silence(&self, by: Duration) {
        let mut word = lock(&self.word);
        word.heard = word.heard.checked_sub(by).unwrap();
        word.tried = word.tried.checked_sub(by).unwrap();
    }

    fn usable_for(&self, count: usize) -> bool {
        !self.stopped.load(Ordering::Acquire) && self.held >= count
    }

    fn newest(&self, count: usize) -> Vec<Bar> {
        let bars = lock(&self.bars);
        let skip = bars.len().saturating_sub(count);
        bars.values().skip(skip).cloned().collect()
    }

    /// The bars held from before `bars`, which are what the program sends anew: none where the new
    /// ones are as many as are held. `None` where the two do not join in one bar of the same price.
    fn before(&self, bars: &[Bar]) -> Option<Vec<Bar>> {
        if bars.len() >= self.held {
            return Some(Vec::new());
        }
        let oldest = bars.first()?;
        let held = lock(&self.bars);
        let joins = held.get(&key(oldest.stamp))?.open == oldest.open;
        joins.then(|| {
            held.range(..key(oldest.stamp))
                .map(|(_, bar)| bar.clone())
                .collect()
        })
    }

    fn put(&self, bar: Bar) {
        let now = Instant::now();
        *lock(&self.word) = Word {
            current_ms: (self.now_ms)(),
            from_update: true,
            heard: now,
            tried: now,
            tried_ms: None,
            failed: 0,
        };
        self.insert(&mut lock(&self.bars), bar);
    }

    /// Notes that it could not be asked for again. `sent_ms` is when the request went out, if one
    /// did: held back by a pause, or sent before the close, it is none of [`CLOSING_TRIES`].
    fn failed(&self, ticker: &str, sent_ms: Option<i64>) {
        let mut word = lock(&self.word);
        word.tried = Instant::now();
        word.tried_ms = Some(sent_ms.unwrap_or_else(self.now_ms));
        if let Some(at) = sent_ms {
            word.failed = if is_trading_now(ticker, self.feed, at) {
                0
            } else {
                word.failed + 1
            };
        }
    }

    /// Takes the last bar and those that began since this stream last spoke from `page`, which is of
    /// everything up to when it was asked for, at `asked`. Behind the page, the stream's bars would
    /// put an older last candle back on a chart that has read it, or could not refresh it, so that
    /// it would read the page again each time. The stream still counts as silent.
    fn catch_up(&self, page: &[Bar], asked: Instant) {
        let mut bars = lock(&self.bars);
        let Some((last, open)) = bars.last_key_value().map(|(last, bar)| (*last, bar.open)) else {
            return;
        };
        let from = page.partition_point(|bar| key(bar.stamp) < last);
        let joins = page
            .get(from)
            .is_some_and(|bar| key(bar.stamp) == last && bar.open == open);
        if !joins || lock(&self.word).heard >= asked {
            return;
        }
        for bar in &page[from..] {
            self.insert(&mut bars, bar.clone());
        }
    }

    fn insert(&self, bars: &mut BTreeMap<i64, Bar>, bar: Bar) {
        // EARLY keeps trading on the weekend. Filter before counting back from the
        // newest bar or Saturday can evict the whole of Friday from a short tail.
        // Non-US-equity listings (Globex futures, forex, 24/7 crypto) manage their own sessions.
        if self.is_us_equity
            && self.feed != BarFeed::Regular
            && let Stamp::Instant(at) = bar.stamp
        {
            let hours = if self.feed == BarFeed::Overnight {
                SessionMode::Hours24
            } else {
                SessionMode::Hours23
            };
            if !hours.grid().is_trading(at) {
                return;
            }
        }
        bars.insert(key(bar.stamp), bar);
        if bars.len() > self.held {
            bars.pop_first();
        }
    }
}

fn key(stamp: Stamp) -> i64 {
    match stamp {
        Stamp::Instant(ms) => ms,
        Stamp::Day(day) => day,
    }
}

pub(super) fn bars(gateway: &TwsGateway, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error> {
    let size = bar_size(request.length)?;
    let mut contract = contract(request.ticker);
    if request.feed == BarFeed::AdjustedLast
        && (request.length != Timeframe::DAY_1
            || contract.security_type != Some(SecurityType::Stock)
            || local_charts_market_core::market::ibkr_listing::parse(request.ticker).is_some())
    {
        return Err(Error::Malformed(
            "ADJUSTED_LAST requires a US stock and daily bars".into(),
        ));
    }
    if request.feed == BarFeed::Overnight
        && local_charts_market_core::market::ibkr_listing::parse(request.ticker).is_none()
    {
        // Server 228 returns 10375 for the former OVERNIGHT route. Earlier
        // servers use that name for the off-exchange session.
        contract.exchange = if gateway.connected_client()?.server_version() >= 228 {
            "EARLY"
        } else {
            "OVERNIGHT"
        }
        .into();
    }
    if request.feed == BarFeed::AdjustedLast
        || contract.security_type == Some(SecurityType::ContinuousFuture)
    {
        // Both ADJUSTED_LAST and continuous roots require a blank endDateTime.
        // Share on-demand history without a quote line or keepUpToDate subscription.
        gateway.connected_client()?;
        let now = (gateway.patience.now_ms)();
        return blank_end_history(gateway, request, size, &contract, now);
    }
    match request.before_ms {
        None => newest(gateway, request, size, &contract),
        Some(before_ms)
            if request.length == Timeframe::DAY_1 && option::parse(request.ticker).is_none() =>
        {
            // Validate the active endpoint even on a cache hit. Reconnecting clears old slots.
            gateway.connected_client()?;
            let now = (gateway.patience.now_ms)();
            let grid = local_charts_market_core::DataSource::Ibkr.market_grid(request.ticker);
            let opened_before =
                |rows: &[Bar]| rows.partition_point(|b| b.stamp.open_ms(grid) < Some(before_ms));
            let window =
                match daily::count_from_now(grid, request.feed, before_ms, request.count, now) {
                    Some(count) => BarsRequest {
                        before_ms: Some(now.saturating_add(1)),
                        count,
                        ..*request
                    },
                    None => *request,
                };
            let mut rows = gateway.daily.load(
                &window,
                now,
                |urgency| turn(gateway, &window, Kind::History, urgency),
                |rows, whole| {
                    let before = opened_before(rows);
                    before >= request.count || (whole && before > 0)
                },
                |count, slot| {
                    older(
                        gateway,
                        &BarsRequest { count, ..window },
                        size,
                        &contract,
                        slot,
                        now,
                    )
                },
            )?;
            rows.truncate(opened_before(&rows));
            rows.drain(..rows.len().saturating_sub(request.count));
            Ok(rows)
        }
        Some(_) => {
            let now = (gateway.patience.now_ms)();
            let slot = turn(gateway, request, Kind::History, &work_queue::urgency)?;
            older(gateway, request, size, &contract, slot, now)
        }
    }
}

/// A dated page as one request of its own: no cache, no shared read.
#[cfg(test)]
pub(super) fn dated_page(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
) -> Result<Vec<Bar>, Error> {
    let mut contract = contract(request.ticker);
    if request.feed == BarFeed::Overnight {
        contract.exchange = "EARLY".into();
    }
    let size = bar_size(request.length)?;
    older(
        gateway,
        request,
        size,
        &contract,
        gateway.meter.pace.unpaced(),
        (gateway.patience.now_ms)(),
    )
}

/// Waits until `request` may go to the program.
fn turn(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    kind: Kind,
    urgency: &dyn Fn() -> Urgency,
) -> Result<Slot, Error> {
    let ask = Ask {
        ticker: request.ticker,
        length: request.length,
        end: request.before_ms,
        limit: open_limit(gateway.wanted().reserved_lines()),
    };
    gateway
        .meter
        .pace
        .wait(ask, urgency, || gateway.meter.check(kind))
}

/// What `ticker` names to the program: any qualified IBKR listing (stock, future, index, forex,
/// commodity, crypto, CFD, mutual fund, bond), an option contract by its OCC symbol, else a US
/// SMART share.
pub(super) fn contract(ticker: &str) -> Contract {
    if let Some(listing) = local_charts_market_core::market::ibkr_listing::parse(ticker) {
        use local_charts_market_core::market::ibkr_listing::Kind;
        return match listing.kind {
            Kind::Stock => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::Stock),
                symbol: listing.ticker.replace('.', " ").into(),
                exchange: "SMART".into(),
                primary_exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            // The continuous instrument follows the root through rolls. Pinning
            // the conId returned for its current front month would freeze it.
            Kind::ContinuousFuture => Contract {
                security_type: Some(SecurityType::ContinuousFuture),
                symbol: listing.ticker.into(),
                exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            Kind::Future => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::Future),
                local_symbol: listing.ticker.to_owned(),
                exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            Kind::Index => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::Index),
                symbol: listing.ticker.into(),
                exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            Kind::Forex => {
                let base = listing
                    .ticker
                    .split_once('.')
                    .map_or(listing.ticker, |(base, _)| base);
                Contract {
                    contract_id: listing.con_id,
                    security_type: Some(SecurityType::ForexPair),
                    symbol: base.into(),
                    exchange: listing.exchange.into(),
                    currency: listing.currency.into(),
                    ..Contract::default()
                }
            }
            Kind::Commodity => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::Commodity),
                symbol: listing.ticker.into(),
                exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            Kind::Crypto => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::Crypto),
                symbol: listing.ticker.into(),
                exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            Kind::Cfd => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::CFD),
                symbol: listing.ticker.into(),
                exchange: "SMART".into(),
                primary_exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            Kind::MutualFund => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::MutualFund),
                symbol: listing.ticker.into(),
                exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
            Kind::Bond => Contract {
                contract_id: listing.con_id,
                security_type: Some(SecurityType::Bond),
                exchange: listing.exchange.into(),
                currency: listing.currency.into(),
                ..Contract::default()
            },
        };
    }
    if option::parse(ticker).is_some() {
        let (root, tail) = ticker.split_at(ticker.len() - OCC_TAIL);
        return Contract {
            security_type: Some(SecurityType::Option),
            local_symbol: format!("{root:<6}{tail}"),
            exchange: "SMART".into(),
            currency: "USD".into(),
            ..Contract::default()
        };
    }
    Contract::stock(ticker)
        .on_exchange("SMART")
        .in_currency("USD")
        .build()
}

pub(super) fn what_to_show(ticker: &str) -> WhatToShow {
    if local_charts_market_core::market::ibkr_listing::parse(ticker)
        .is_some_and(|l| l.uses_midpoint())
    {
        WhatToShow::MidPoint
    } else {
        WhatToShow::Trades
    }
}

fn trading_hours_for(ticker: &str, feed: BarFeed) -> TradingHours {
    if feed.is_settlement() {
        // Daily settlement bars on IBKR come from the regular session (useRTH = 1).
        return TradingHours::Regular;
    }
    if local_charts_market_core::market::ibkr_listing::parse(ticker)
        .is_some_and(|l| l.uses_extended_rth_off())
    {
        TradingHours::Extended
    } else {
        trading_hours(feed)
    }
}

fn bar_size(length: Timeframe) -> Result<BarSize, Error> {
    Ok(if length == Timeframe::MINUTE_1 {
        BarSize::Min
    } else if length == Timeframe::MINUTE_5 {
        BarSize::Min5
    } else if length == Timeframe::MINUTE_15 {
        BarSize::Min15
    } else if length == Timeframe::MINUTE_30 {
        BarSize::Min30
    } else if length == Timeframe::DAY_1 {
        BarSize::Day
    } else {
        return Err(Error::Malformed(format!(
            "no {} bars from Interactive Brokers",
            length.label()
        )));
    })
}

/// How far back the program is asked for `count` bars: whole days, with some to spare for the
/// half days that hold fewer. A page that comes back short reads as the start of the history.
fn duration_for(
    ticker: &str,
    length: Timeframe,
    count: usize,
    feed: BarFeed,
) -> ibapi::market_data::historical::Duration {
    if length != Timeframe::DAY_1
        && let Some(listing) = local_charts_market_core::market::ibkr_listing::parse(ticker)
    {
        use local_charts_market_core::market::ibkr_listing::Kind;
        let session = match listing.kind {
            Kind::Future | Kind::ContinuousFuture | Kind::Commodity => Some(23 * 3600),
            Kind::Forex | Kind::Crypto => Some(24 * 3600),
            _ => None,
        };
        let seconds = count as u64 * (length.nominal_ms() as u64 / 1000);
        if let Some(session) = session {
            let days = seconds.div_ceil(session) + 2;
            return (days.min(MOST_DAYS) as i32).days();
        }
        // An exchange that trades less of a day than New York needs more days.
        let session = listing.schedule().map(|schedule| {
            let week = schedule.open_week();
            (week.ms / week.days / 1_000) as u64
        });
        if feed == BarFeed::Regular
            && let Some(session) = session.filter(|session| *session < SESSION_SECONDS)
        {
            return sessions(seconds, session);
        }
    }
    duration(length, count, feed)
}

/// The newest `count` bars and no more than they need, for a series whose older bars are held.
fn tail_duration(
    length: Timeframe,
    count: usize,
    feed: BarFeed,
) -> ibapi::market_data::historical::Duration {
    let seconds = count as i64 * length.nominal_ms() / 1_000;
    if length == Timeframe::DAY_1 {
        return duration(length, count, feed);
    }
    if seconds > 86_400 {
        // Counted by the clock, over the days the market was shut.
        return ((seconds / 86_400) as i32 + 2).days();
    }
    (seconds as i32).seconds()
}

/// How many calendar days before its end a request for `count` daily bars reaches, at the least.
pub(super) fn days_back(count: usize, feed: BarFeed) -> i64 {
    let text = duration(Timeframe::DAY_1, count, feed).to_string();
    let (number, unit) = text.split_once(' ').unwrap_or_default();
    let number: i64 = number.parse().unwrap_or(0);
    number * if unit == "Y" { 365 } else { 1 }
}

fn duration(
    length: Timeframe,
    count: usize,
    feed: BarFeed,
) -> ibapi::market_data::historical::Duration {
    if length == Timeframe::DAY_1 {
        let years = if feed == BarFeed::AdjustedLast {
            // Over long windows holidays accumulate. A five-of-seven estimate can miss
            // months of a decades-long study and this feed cannot page back for them.
            let days = count.saturating_mul(365).div_ceil(240).saturating_add(7);
            if days <= 360 {
                return (days as i32).days();
            }
            days.div_ceil(365)
        } else if count > FEW_DAYS {
            count.div_ceil(YEAR_OF_SESSIONS)
        } else {
            // Calendar days: five of every seven are sessions.
            let days = count * 7 / 5 + 7;
            if days <= 360 {
                return (days as i32).days();
            }
            days.div_ceil(365)
        };
        return (years.min(MOST_YEARS) as i32).years();
    }
    let seconds = count as u64 * (length.nominal_ms() as u64 / 1000);
    // The supplemental request must reach back across the same dates as SMART.
    // It fills gaps in those dates, not a separate history of 'count' nights.
    let session = match feed {
        BarFeed::Regular
        | BarFeed::AdjustedLast
        | BarFeed::FuturesSettlement
        | BarFeed::ContinuousBackAdjustedSettlement => SESSION_SECONDS,
        // The same SMART subscription also serves charts showing only 04:00–20:00.
        // A shorter duration would look like the start of history after filtering.
        BarFeed::Extended | BarFeed::Overnight | BarFeed::ContinuousBackAdjusted => 16 * 3600,
    };
    sessions(seconds, session)
}

/// The days that hold `seconds` of trading in sessions of `session` seconds.
fn sessions(seconds: u64, session: u64) -> ibapi::market_data::historical::Duration {
    let days = seconds.div_ceil(session);
    // Up to five half days in a year and a quarter, and today, which may have just begun.
    let days = days + 2 + days / 40;
    (days.min(MOST_DAYS) as i32).days()
}

fn trading_hours(feed: BarFeed) -> TradingHours {
    match feed {
        BarFeed::Regular
        | BarFeed::AdjustedLast
        | BarFeed::FuturesSettlement
        | BarFeed::ContinuousBackAdjustedSettlement => TradingHours::Regular,
        BarFeed::Extended | BarFeed::Overnight | BarFeed::ContinuousBackAdjusted => {
            TradingHours::Extended
        }
    }
}

/// How many bars' worth of time to ask for, for `count` bars of `ticker`.
fn reach(ticker: &str, count: usize) -> usize {
    if option::parse(ticker).is_some() {
        count.saturating_mul(OPTION_REACH)
    } else {
        count
    }
}

/// Caps option historical request durations so weekly/short-dated option contracts don't ask
/// HMDS for `365 D` of intraday bars (which routinely stalls past `FIRST_ANSWER_WITHIN`).
fn option_duration_for(
    length: Timeframe,
    count: usize,
    feed: BarFeed,
) -> ibapi::market_data::historical::Duration {
    let max_days: u64 = if length == Timeframe::MINUTE_1 {
        5
    } else if length == Timeframe::MINUTE_5 {
        14
    } else if length == Timeframe::MINUTE_15 {
        30
    } else if length == Timeframe::MINUTE_30 {
        60
    } else {
        180
    };
    let raw = duration(length, count, feed);
    let text = raw.to_string();
    let (n, unit) = text.split_once(' ').unwrap_or_default();
    let n: u64 = n.parse().unwrap_or(max_days);
    let days = match unit {
        "Y" => n.saturating_mul(365),
        "D" => n,
        _ => return raw,
    };
    (days.min(max_days) as i32).days()
}

fn is_option_competing_or_timeout(error: &Error) -> bool {
    match error {
        Error::TimedOut => true,
        Error::Refused { code: 10197, .. } => true,
        Error::Refused { code: 162, message } => {
            message.to_ascii_lowercase().contains("competing")
        }
        _ => false,
    }
}

fn is_option_no_data(error: &Error) -> bool {
    local_charts_market::ibkr_error(error.clone()).kind
        == local_charts_market::error::ErrorKind::NoData
}

fn newest(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    size: BarSize,
    contract: &Contract,
) -> Result<Vec<Bar>, Error> {
    let live_key = (request.ticker.to_owned(), request.length, request.feed);
    let opening = {
        let mut gates = lock(&gateway.opening);
        gates.retain(|_, weak| weak.strong_count() > 0);
        let weak = gates.entry(live_key.clone()).or_default();
        weak.upgrade().unwrap_or_else(|| {
            let new = Arc::new(std::sync::Mutex::new(()));
            *weak = Arc::downgrade(&new);
            new
        })
    };
    let _lease = lock(&opening);
    // Even a cache hit must belong to the currently configured, connected socket.
    gateway.connected_client()?;
    let held = lock(&gateway.live)
        .get(&live_key)
        .cloned()
        .filter(|live| live.usable_for(request.count));
    let sent_ms = std::cell::Cell::new(None);
    let Some(live) = held else {
        return ask(gateway, request, size, contract, live_key, None, &sent_ms);
    };
    live.touch();
    let word = *lock(&live.word);
    let now = (gateway.patience.now_ms)();
    let last_session_ms = word.tried_ms.unwrap_or(word.current_ms);
    let needs_upgrade = live.snapshot_only
        && is_trading_now(request.ticker, request.feed, now)
        && (!is_trading_now(request.ticker, request.feed, last_session_ms)
            || word.tried.elapsed() >= gateway.patience.quiet);
    if !needs_upgrade
        && !gateway
            .patience
            .lost(request.ticker, word, request.feed)
    {
        gateway.meter.reused();
        return Ok(live.newest(request.count));
    }
    let answer = ask(
        gateway,
        request,
        size,
        contract,
        live_key,
        Some(&live),
        &sent_ms,
    );
    match answer {
        // A program that will not answer just now leaves the chart the bars it has, and is asked
        // again after as long a silence.
        Err(Error::Refused { .. } | Error::TimedOut | Error::ConnectionLost)
            if live.usable_for(request.count) =>
        {
            live.failed(request.ticker, sent_ms.get());
            gateway.meter.reused();
            Ok(live.newest(request.count))
        }
        answer => answer,
    }
}

/// Fetches a plain historical snapshot (`keepUpToDate = false`) for an option contract
/// (after hours, or as a clean fallback when `keepUpToDate = true` stalls or hits competing
/// session 10197), falling back to `MidPoint` on `NoData` and shorter duration on `TimedOut`.
fn ask_option_snapshot(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    size: BarSize,
    contract: &Contract,
    live_key: LiveKey,
    silent: Option<&Live>,
    sent_ms: &std::cell::Cell<Option<i64>>,
) -> Result<Vec<Bar>, Error> {
    let _slot = turn(gateway, request, Kind::History, &work_queue::urgency)?;
    let wanted = request.count.max(1);
    let opened = Instant::now();
    let now_ms = gateway.patience.now_ms;
    let primary_dur = option_duration_for(request.length, reach(request.ticker, wanted), request.feed);
    let short_dur = if request.length == Timeframe::MINUTE_1 {
        2.days()
    } else {
        7.days()
    };
    let hours = trading_hours_for(request.ticker, request.feed);

    let fetch_once = |what: WhatToShow,
                      dur: ibapi::market_data::historical::Duration|
     -> Result<(Vec<Bar>, Arc<ibapi::client::blocking::Client>, super::Stamp), Error> {
        let ((page, owner, owner_stamp), _guard) = gateway.dispatch(Kind::History, |client| {
            let owner_stamp = super::Stamp::read(client);
            sent_ms.set(Some(now_ms()));
            client
                .historical_data(contract, size)
                .duration(dur)
                .what_to_show(what)
                .trading_hours(hours)
                .subscribe()
                .map(|stream| (stream, client.clone(), owner_stamp))
        })?;
        let bars = whole_page(gateway, request, &page)?;
        Ok((bars, owner, owner_stamp))
    };

    let (first, owner, owner_stamp) = match fetch_once(WhatToShow::Trades, primary_dur) {
        Ok(res) if !res.0.is_empty() => res,
        Ok(_) => match fetch_once(WhatToShow::MidPoint, primary_dur) {
            Ok(res) => res,
            Err(err) => return Err(err),
        },
        Err(ref err) if is_option_no_data(err) => fetch_once(WhatToShow::MidPoint, primary_dur)?,
        Err(Error::TimedOut) => match fetch_once(WhatToShow::Trades, short_dur) {
            Ok(res) => res,
            Err(ref err) if is_option_no_data(err) => {
                fetch_once(WhatToShow::MidPoint, short_dur)?
            }
            Err(err) => return Err(err),
        },
        Err(err) => return Err(err),
    };

    let (held, before) = silent
        .filter(|silent| silent.held > wanted)
        .and_then(|silent| Some((silent.held, silent.before(&first)?)))
        .unwrap_or((wanted, Vec::new()));
    let answered = Instant::now();
    let live = Arc::new(Live {
        opened,
        owner_stamp,
        bars: std::sync::Mutex::new(BTreeMap::new()),
        held,
        feed: request.feed,
        is_us_equity: true,
        snapshot_only: true,
        touched: std::sync::Mutex::new(answered),
        word: std::sync::Mutex::new(Word {
            current_ms: sent_ms.get().unwrap_or_else(now_ms),
            from_update: false,
            heard: answered,
            tried: answered,
            tried_ms: None,
            failed: 0,
        }),
        now_ms,
        stopped: AtomicBool::new(false),
        cancel: std::sync::Mutex::new(None),
    });
    for b in before.into_iter().chain(first) {
        live.insert(&mut lock(&live.bars), b);
    }
    let answer = live.newest(request.count);
    {
        let link = lock(&gateway.link);
        if matches!(link.as_ref(), Some(super::Link::Up { client, wanted, .. })
            if Arc::ptr_eq(&owner, client) && *wanted == gateway.wanted() && client.is_connected())
        {
            let mut kept = lock(&gateway.live);
            if let Some(old) = kept.remove(&live_key) {
                old.stop();
            }
            let cap = kept_limit(super::config::current().reserved_lines());
            while kept.len() >= cap {
                let Some(oldest) = kept
                    .iter()
                    .min_by_key(|(_, held)| *lock(&held.touched))
                    .map(|(key, _)| key.clone())
                else {
                    break;
                };
                if let Some(held) = kept.remove(&oldest) {
                    held.stop();
                }
            }
            kept.insert(live_key, live);
        }
    }
    Ok(answer)
}

/// Sends a new kept request and answers with its first bars. The request it replaces, if any,
/// stays until this one has answered, and leaves it the older bars, `silent` being the one that
/// says nothing: a refresh asks for the last few, and the charts of the stream need them all.
/// `sent_ms` tells when the request went out, also of one that failed.
fn ask(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    size: BarSize,
    contract: &Contract,
    live_key: LiveKey,
    silent: Option<&Live>,
    sent_ms: &std::cell::Cell<Option<i64>>,
) -> Result<Vec<Bar>, Error> {
    let is_option = option::parse(request.ticker).is_some();
    if is_option && !is_trading_now(request.ticker, request.feed, (gateway.patience.now_ms)()) {
        return ask_option_snapshot(gateway, request, size, contract, live_key, silent, sent_ms);
    }

    let slot = turn(gateway, request, Kind::Live, &work_queue::urgency)?;
    let wanted = request.count.max(1);
    let opened = Instant::now();
    let now_ms = gateway.patience.now_ms;
    let dur = if is_option {
        option_duration_for(request.length, reach(request.ticker, wanted), request.feed)
    } else {
        duration_for(
            request.ticker,
            request.length,
            reach(request.ticker, wanted),
            request.feed,
        )
    };
    let ((subscription, owner, owner_stamp), request_guard) =
        gateway.dispatch(Kind::Live, |client| {
            let owner_stamp = super::Stamp::read(client);
            sent_ms.set(Some(now_ms()));
            client
                .historical_data(contract, size)
                .duration(dur)
                .what_to_show(what_to_show(request.ticker))
                .trading_hours(trading_hours_for(request.ticker, request.feed))
                .subscribe_with_updates()
                .map(|stream| (stream, client.clone(), owner_stamp))
        })?;
    let raw_first = match first_bars(gateway, request, &subscription) {
        Ok(bars) => bars,
        Err(err)
            if is_option
                && (is_option_competing_or_timeout(&err) || is_option_no_data(&err)) =>
        {
            subscription.cancel();
            drop((subscription, request_guard, slot));
            return ask_option_snapshot(
                gateway, request, size, contract, live_key, silent, sent_ms,
            );
        }
        Err(err) => return Err(err),
    };
    let first: Vec<Bar> = raw_first.iter().filter_map(bar).collect();
    let (held, before) = silent
        .filter(|silent| silent.held > wanted)
        .and_then(|silent| Some((silent.held, silent.before(&first)?)))
        .unwrap_or((wanted, Vec::new()));
    let answered = Instant::now();
    let live = Arc::new(Live {
        opened,
        owner_stamp,
        bars: std::sync::Mutex::new(BTreeMap::new()),
        held,
        feed: request.feed,
        is_us_equity: local_charts_market_core::market::ibkr_listing::parse(request.ticker)
            .is_none(),
        snapshot_only: false,
        touched: std::sync::Mutex::new(Instant::now()),
        word: std::sync::Mutex::new(Word {
            current_ms: sent_ms.get().unwrap_or_else(now_ms),
            from_update: false,
            heard: answered,
            tried: answered,
            tried_ms: None,
            failed: 0,
        }),
        now_ms,
        stopped: AtomicBool::new(false),
        cancel: std::sync::Mutex::new(None),
    });
    for bar in before.into_iter().chain(first) {
        live.insert(&mut lock(&live.bars), bar);
    }
    let answer = live.newest(request.count);
    keep(
        gateway,
        &owner,
        live_key,
        live,
        subscription,
        (request_guard, slot),
    )?;
    Ok(answer)
}

/// Waits for the bars that answer `request`, on the overnight venue longer than elsewhere.
fn first_bars(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    subscription: &ibapi::client::blocking::Subscription<HistoricalDataFrame>,
) -> Result<Vec<ibapi::market_data::historical::Bar>, Error> {
    let address = gateway.address();
    let asked = Instant::now();
    let patience = if request.feed == BarFeed::Overnight {
        FIRST_NIGHT_WITHIN
    } else if local_charts_market_core::DataSource::Ibkr.is_continuous_future(request.ticker) {
        FIRST_CONTINUOUS_WITHIN
    } else if request.length == Timeframe::DAY_1
        && request
            .before_ms
            .is_some_and(|end| !ends_now(end, (gateway.patience.now_ms)()))
    {
        FIRST_DATED_DAYS_WITHIN
    } else {
        FIRST_ANSWER_WITHIN
    };
    loop {
        // In slices, so that a program that quits meanwhile is noticed.
        match subscription.next_timeout(Duration::from_secs(2)) {
            Some(Ok(SubscriptionItem::Data(HistoricalDataFrame::Bars(bars)))) => {
                #[cfg(test)]
                super::pacing::trace("stream answered", request, asked.elapsed());
                note_answer(gateway, request, true);
                return Ok(bars);
            }
            Some(Ok(SubscriptionItem::Notice(notice)))
                if notice.is_error() && notice.code != OTHER_SERIES =>
            {
                return Err(gateway.meter.refused(notice.code, notice.message));
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                return Err(gateway.meter.record(wire_error(error, || address.clone())));
            }
            None if !gateway.is_up() => return Err(Error::NotRunning(address)),
            None if asked.elapsed() >= patience => {
                #[cfg(test)]
                super::pacing::trace("stream SILENT", request, asked.elapsed());
                note_answer(gateway, request, false);
                return Err(Error::TimedOut);
            }
            None => {}
        }
    }
}

/// Tells the queue whether Interactive Brokers keeps up. The overnight venue is slow by itself,
/// so its silence says nothing about the rest.
fn note_answer(gateway: &TwsGateway, request: &BarsRequest<'_>, answered: bool) {
    if answered {
        gateway.meter.pace.answered();
    } else if request.feed != BarFeed::Overnight {
        gateway.meter.pace.unanswered(request.ticker);
    }
}

/// Eviction and a late exit of the previous stream can race. A reader only
/// removes its own entry. It cannot remove the replacement for the same ticker.
struct Reader {
    key: LiveKey,
    live: Arc<Live>,
    registry: std::sync::Weak<std::sync::Mutex<std::collections::HashMap<LiveKey, Arc<Live>>>>,
    _open: (Request, Slot),
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.live.stop();
        if let Some(registry) = self.registry.upgrade() {
            let mut kept = lock(&registry);
            if kept
                .get(&self.key)
                .is_some_and(|held| Arc::ptr_eq(held, &self.live))
            {
                kept.remove(&self.key);
            }
        }
    }
}

/// Reads the program's updates into `live` until nobody asks for it.
fn keep(
    gateway: &TwsGateway,
    owner: &Arc<ibapi::client::blocking::Client>,
    live_key: LiveKey,
    live: Arc<Live>,
    subscription: ibapi::client::blocking::Subscription<HistoricalDataFrame>,
    open: (Request, Slot),
) -> Result<(), Error> {
    let subscription = Arc::new(subscription);
    {
        let link = lock(&gateway.link);
        if !matches!(link.as_ref(), Some(super::Link::Up { client, wanted, .. })
            if Arc::ptr_eq(owner, client) && *wanted == gateway.wanted() && client.is_connected())
        {
            return Err(Error::Disconnected);
        }
        let current = super::Stamp::read(owner);
        if current.lost || current.invalidates_streams(live.owner_stamp) {
            return Err(Error::Disconnected);
        }
        *lock(&live.cancel) = Some(Arc::clone(&subscription));
        let mut kept = lock(&gateway.live);
        if let Some(old) = kept.remove(&live_key) {
            old.stop();
        }
        let cap = kept_limit(super::config::current().reserved_lines());
        while kept.len() >= cap {
            let Some(oldest) = kept
                .iter()
                .min_by_key(|(_, held)| *lock(&held.touched))
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(held) = kept.remove(&oldest) {
                held.stop();
            }
        }
        kept.insert(live_key.clone(), live.clone());
    }
    let reader = Reader {
        key: live_key,
        live: live.clone(),
        registry: Arc::downgrade(&gateway.live),
        _open: open,
    };
    let idle = gateway.patience.idle;
    let meter = gateway.meter.clone();
    std::thread::Builder::new()
        .name("ibkr-live-bars".to_owned())
        .spawn(move || {
            let _reader = reader;
            while !live.stopped.load(Ordering::Acquire) && !subscription.is_terminated() {
                let left = idle.saturating_sub(lock(&live.touched).elapsed());
                if left.is_zero() {
                    break;
                }
                match subscription.next_timeout(left.min(Duration::from_secs(2))) {
                    Some(Ok(SubscriptionItem::Data(HistoricalDataFrame::Update(update)))) => {
                        if let Some(update) = bar(&update) {
                            live.put(update);
                        }
                    }
                    Some(Ok(SubscriptionItem::Notice(n)))
                        if n.is_error() && n.code != OTHER_SERIES =>
                    {
                        meter.refused(n.code, n.message);
                        break;
                    }
                    Some(Ok(SubscriptionItem::Data(_) | SubscriptionItem::Notice(_))) => {}
                    Some(Err(ibapi::Error::Cancelled)) if live.stopped.load(Ordering::Acquire) => {
                        break;
                    }
                    // A gap in the stream or an error: the bars may have missed some, so the
                    // next ask starts it again.
                    Some(Err(ibapi::Error::Notice(n))) => {
                        meter.refused(n.code, n.message);
                        break;
                    }
                    Some(Ok(SubscriptionItem::Gap(_)) | Err(_)) => break,
                    None => {}
                }
            }
            // Cancel before reporting a free slot.
            lock(&live.cancel).take();
            subscription.cancel();
            drop(subscription);
        })
        .map(|_| ())
        .map_err(|_| Error::TimedOut)
}

// A blank-ended request has no end timestamp on the wire. Use the actual
// close of the period, including a Friday before a weekend, to cut replay.
fn visible_in_history(
    stamp: Stamp,
    grid: local_charts_market_core::market::bucket::Grid,
    length: Timeframe,
    end: i64,
    current: bool,
) -> bool {
    stamp
        .open_ms(grid)
        .is_some_and(|open| open < end && (current || grid.session_end_ms(length, open) <= end))
}

fn blank_end_history(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    size: BarSize,
    contract: &Contract,
    now: i64,
) -> Result<Vec<Bar>, Error> {
    let end = request.before_ms.unwrap_or_else(|| now.saturating_add(1));
    let interval = request.length.nominal_ms();
    let lag = now.saturating_sub(end).max(0) as u64;
    // A past page must include the intervening bars, then trim them locally.
    // No explicit end, synthetic roll or silent fallback to an outright.
    let skipped = if lag == 0 {
        0
    } else {
        // Include the bar straddling the requested end, even when the
        // newest tick just crossed an interval or the DST boundary.
        lag.div_ceil(interval as u64).saturating_add(1)
    };
    if skipped >= continuous::MOST as u64 {
        return Ok(Vec::new());
    }
    // Every query for this feed and interval has the same wire end.
    // Cache that untrimmed answer once, then cut each reader's own range.
    // A past reader can never put a shortened page into the current slot.
    let window = BarsRequest {
        count: request
            .count
            .max(1)
            .saturating_add(skipped as usize)
            .min(continuous::MOST),
        before_ms: None,
        ..*request
    };
    let grid = local_charts_market_core::DataSource::Ibkr.market_grid(request.ticker);
    let (what, hours) = if request.feed == BarFeed::AdjustedLast {
        (WhatToShow::AdjustedLast, TradingHours::Regular)
    } else if request.feed.is_settlement() {
        (what_to_show(request.ticker), TradingHours::Regular)
    } else {
        (what_to_show(request.ticker), TradingHours::Extended)
    };
    let visible = |item: &Bar| visible_in_history(item.stamp, grid, request.length, end, lag == 0);
    let wait = |urgency: &dyn Fn() -> Urgency| turn(gateway, request, Kind::History, urgency);
    let sent = std::cell::Cell::new(false);
    let read = |duration| {
        let (page, _guard) = gateway.dispatch(Kind::History, |client| {
            sent.set(true);
            client
                .historical_data(contract, size)
                .duration(duration)
                .what_to_show(what)
                .trading_hours(hours)
                .subscribe()
        })?;
        whole_page(gateway, request, &page)
    };
    let whole = |count| duration_for(request.ticker, request.length, count, request.feed);
    let mut bars = if contract.security_type == Some(SecurityType::ContinuousFuture) {
        // The hours are known of the exchanges on CME's clock and Cboe's. Others are taken for open.
        let timed = local_charts_market_core::market::ibkr_listing::parse(request.ticker)
            .is_some_and(|listing| {
                matches!(listing.exchange, "CME" | "CBOT" | "COMEX" | "NYMEX" | "CFE")
            });
        let duration = |wanted| match wanted {
            continuous::Read::Tail(count) => tail_duration(request.length, count, request.feed),
            continuous::Read::Whole(count) => whole(count),
        };
        let back_adjusted = request.feed.is_back_adjusted();
        let read_continuous = |wanted: continuous::Read, _slot: Slot| {
            if back_adjusted {
                back_adjusted_continuous(
                    gateway,
                    request,
                    size,
                    what,
                    hours,
                    wanted,
                    duration(wanted),
                    grid,
                    now,
                    &sent,
                )
            } else {
                read(duration(wanted))
            }
        };
        let source = continuous::Source {
            clock: gateway.patience.now_ms,
            trades: &|at| !timed || is_trading_now(request.ticker, request.feed, at),
            covers: &|rows| rows.partition_point(visible) >= request.count,
            same_window: &|a, b| duration(a).to_string() == duration(b).to_string(),
            turn: &wait,
            read: &read_continuous,
            was_sent: &|| sent.replace(false),
        };
        let (bars, served) = gateway.continuous.load(&window, &source)?;
        // How the newest bars stand says nothing of a time in the past that they reach.
        if lag == 0 || served.age.as_millis() as i64 > lag as i64 {
            crate::service::served::tell((request.ticker, request.length), served);
        }
        bars
    } else {
        gateway.daily.load(
            &window,
            now,
            wait,
            |rows, whole| {
                let before = rows.partition_point(visible);
                before >= request.count || (whole && before > 0)
            },
            |count, _slot| read(whole(count)),
        )?
    };
    // Rows are ordered by the port. Remove only the right edge that has
    // not closed at the replay date, avoiding a calendar pass over history.
    let len = bars.partition_point(visible);
    bars.truncate(len);
    bars.drain(..bars.len().saturating_sub(request.count));
    Ok(bars)
}

/// Builds a back-adjusted continuous futures series directly from the family's dated
/// contracts (active and expired deliveries) using additive roll-gap back-adjustment.
/// Never falls back silently to unadjusted prices.
#[allow(clippy::too_many_arguments)]
fn back_adjusted_continuous(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    size: BarSize,
    what: WhatToShow,
    hours: TradingHours,
    wanted: continuous::Read,
    duration: ibapi::market_data::historical::Duration,
    grid: local_charts_market_core::market::bucket::Grid,
    now: i64,
    sent: &std::cell::Cell<bool>,
) -> Result<Vec<Bar>, Error> {
    use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
    use local_charts_market_core::market::futures::{
        ContinuousAdjustment, ContractLeg, RollRule, stitch_continuous,
    };
    use local_charts_market_core::market::{ibkr_listing, session};

    const MAX_BACK_ADJUST_LEGS: usize = 12;

    let listing = ibkr_listing::parse(request.ticker)
        .ok_or_else(|| Error::Malformed("back-adjusted feed requires a continuous future".into()))?;
    let family = super::futures::Family::new(listing.ticker, listing.exchange, listing.currency);
    let chain = gateway.dated_futures_with_expired(&family)?;
    if chain.is_empty() {
        return Err(Error::Refused {
            code: 162,
            message: "No dated contracts available for back-adjusted continuous series".into(),
        });
    }

    let today_day = session::local_day(now);
    let (y, m, d) = civil_from_days(today_day);
    let today = (y * 10000 + m * 100 + d) as u32;
    let expiry_of = |share: &local_charts_market::ports::gateway::Share| {
        share
            .future
            .as_ref()
            .and_then(|f| f.expiry.or_else(|| f.month.map(|month| month * 100 + 28)))
            .unwrap_or(u32::MAX)
    };
    let expiry_day_of = |share: &local_charts_market::ports::gateway::Share| -> Option<i64> {
        let expiry = expiry_of(share);
        if expiry == u32::MAX {
            return None;
        }
        let ey = (expiry / 10000) as i64;
        let em = ((expiry / 100) % 100) as i64;
        let ed = (expiry % 100) as i64;
        Some(days_from_civil(ey, em, ed))
    };

    let count = match wanted {
        continuous::Read::Whole(n) | continuous::Read::Tail(n) => n,
    };
    let horizon_days = if request.length == Timeframe::DAY_1 {
        ((count as i64) * 7 / 5 + 14).max(14)
    } else {
        let secs = (count as i64).saturating_mul((request.length.nominal_ms() / 1_000).max(1));
        let trading_days = (secs + 16 * 3_600 - 1) / (16 * 3_600);
        (trading_days * 7 / 5 + 7).max(7)
    };
    let window_start_day = today_day - horizon_days;

    // Keep only contracts whose trading life intersects `[window_start_day, today_day]`
    // (plus one next delivery when rolling), never stitching distant multi-month islands.
    let first_active = chain
        .iter()
        .position(|share| expiry_of(share) >= today)
        .unwrap_or(chain.len().saturating_sub(1));
    let end_idx = (first_active + 2).min(chain.len());
    let first_needed = (0..=first_active)
        .find(|&idx| expiry_day_of(&chain[idx]).is_none_or(|day| day >= window_start_day - 7))
        .unwrap_or(first_active);
    let start_idx = first_needed.max(end_idx.saturating_sub(MAX_BACK_ADJUST_LEGS));
    let selected = &chain[start_idx..end_idx];

    let read_leg = |share: &local_charts_market::ports::gateway::Share,
                    leg_duration: ibapi::market_data::historical::Duration,
                    expired_end: Option<OffsetDateTime>|
     -> Result<Vec<Bar>, Error> {
        let mut leg_contract = Contract {
            contract_id: share.con_id,
            security_type: Some(SecurityType::Future),
            local_symbol: share.ticker.clone(),
            exchange: share.exchange.clone().into(),
            currency: share.currency.clone().into(),
            include_expired: true,
            ..Contract::default()
        };
        if leg_contract.exchange.is_empty() {
            leg_contract.exchange = listing.exchange.into();
        }
        let (page, _guard) = gateway.dispatch(Kind::History, |client| {
            sent.set(true);
            let builder = client
                .historical_data(&leg_contract, size)
                .duration(leg_duration)
                .what_to_show(what)
                .trading_hours(hours);
            if let Some(end_dt) = expired_end {
                builder.ending(end_dt).subscribe()
            } else {
                builder.subscribe()
            }
        })?;
        whole_page(gateway, request, &page)
    };

    let front_key: LiveKey = (request.ticker.to_owned(), request.length, request.feed);

    // For a short tail refresh, read the winning front contract from the last whole stitch
    // (whose cumulative back-adjustment shift is always zero), even during the pre-expiry roll
    // window where volume has already moved to `first_active + 1`.
    if matches!(wanted, continuous::Read::Tail(_)) {
        let remembered = lock(&gateway.front_leg).get(&front_key).copied();
        let front = remembered
            .and_then(|con_id| chain.iter().find(|share| share.con_id == con_id))
            .unwrap_or(&chain[first_active.min(chain.len() - 1)]);
        return read_leg(front, duration, None);
    }

    let calendar_duration = |span_days: i64| -> ibapi::market_data::historical::Duration {
        let days = span_days.max(7) as u64;
        if request.length == Timeframe::DAY_1 {
            if days <= 360 {
                (days as i32).days()
            } else {
                (days.div_ceil(365).min(MOST_YEARS as u64) as i32).years()
            }
        } else {
            (days.min(MOST_DAYS) as i32).days()
        }
    };

    let mut legs = Vec::with_capacity(selected.len());
    let mut stamps = std::collections::HashMap::new();
    for (idx, share) in selected.iter().enumerate() {
        let expiry = expiry_of(share);
        let expiry_day = expiry_day_of(share);
        let expired_end = if expiry < today && expiry < u32::MAX {
            expiry_day.and_then(|day| {
                let end_ms = (day + 2) * 86_400_000;
                OffsetDateTime::from_unix_timestamp_nanos(i128::from(end_ms.min(now)) * 1_000_000)
                    .ok()
            })
        } else {
            None
        };
        let leg_duration = if selected.len() == 1 {
            duration
        } else if idx == 0 {
            let leg_end_day = expiry_day.map_or(today_day, |day| day.min(today_day));
            calendar_duration((leg_end_day - window_start_day + 14).max(14))
        } else {
            let prev_expiry_day = expiry_day_of(&selected[idx - 1]).unwrap_or(window_start_day);
            let leg_end_day = expiry_day.map_or(today_day, |day| day.min(today_day));
            calendar_duration((leg_end_day - prev_expiry_day + 21).max(30))
        };
        let raw_bars = match read_leg(share, leg_duration, expired_end) {
            Ok(rows) => rows,
            Err(error)
                if local_charts_market::ibkr_error(error.clone()).kind
                    == local_charts_market::error::ErrorKind::NoData =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut candles = Vec::with_capacity(raw_bars.len());
        for bar in raw_bars {
            let stamp = bar.stamp;
            if let Some(k) = bar.candle(request.length, grid) {
                stamps.entry(k.open_time).or_insert(stamp);
                candles.push(k);
            }
        }
        if !candles.is_empty() {
            legs.push(ContractLeg {
                symbol: share.ticker.clone(),
                expiry,
                bars: candles,
            });
        }
    }

    if legs.is_empty() {
        return Err(Error::Refused {
            code: 162,
            message: "No dated contract bars returned for back-adjusted continuous series".into(),
        });
    }

    let stitched = stitch_continuous(&legs, RollRule::Volume, ContinuousAdjustment::BackAdjusted);
    if let Some(active_symbol) = stitched.active_symbol.as_deref()
        && let Some(front) = selected.iter().find(|share| share.ticker == active_symbol)
    {
        lock(&gateway.front_leg).insert(front_key, front.con_id);
    }
    let bars = stitched
        .bars
        .into_iter()
        .map(|k| Bar {
            stamp: stamps
                .get(&k.open_time)
                .copied()
                .unwrap_or(Stamp::Instant(k.open_time)),
            open: k.open,
            high: k.high,
            low: k.low,
            close: k.close,
            volume: (!k.volume.is_nan()).then_some(k.volume),
        })
        .collect();
    Ok(bars)
}

/// Whether a page that ends at `before_ms` is one of everything up to `now`.
fn ends_now(before_ms: i64, now: i64) -> bool {
    before_ms >= now.saturating_sub(1_000)
}

/// A page that ends at a date. One that ended at the present when it was asked for, at `now`, is
/// sent without an end: a real Gateway answers that in a second, and took 5 to 17 for the same days
/// with one. What opened since is the caller's to leave out, as it does with every page.
fn older(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    size: BarSize,
    contract: &Contract,
    _slot: Slot,
    now: i64,
) -> Result<Vec<Bar>, Error> {
    let before_ms = request
        .before_ms
        .ok_or_else(|| Error::Malformed("a dated page needs its end".into()))?;
    let end = OffsetDateTime::from_unix_timestamp_nanos(i128::from(before_ms) * 1_000_000)
        .map_err(|error| Error::Malformed(error.to_string()))?;
    let asked = Instant::now();
    let to_now = ends_now(before_ms, now);
    let (page, _count) = gateway.dispatch(Kind::History, |client| {
        let page = client
            .historical_data(contract, size)
            .duration(duration_for(
                request.ticker,
                request.length,
                reach(request.ticker, request.count.max(1)),
                request.feed,
            ))
            .what_to_show(what_to_show(request.ticker))
            .trading_hours(trading_hours_for(request.ticker, request.feed));
        if to_now {
            page.subscribe()
        } else {
            page.ending(end).subscribe()
        }
    })?;
    let bars = whole_page(gateway, request, &page)?;
    if to_now {
        let key = (request.ticker.to_owned(), request.length, request.feed);
        let live = lock(&gateway.live).get(&key).cloned();
        if let Some(live) = live {
            live.catch_up(&bars, asked);
        }
    }
    Ok(bars)
}

/// The bars of a dated page. The client's own download would send the request again by itself after
/// a lost connection, past the queue and its pauses, and gives up before the overnight venue answers.
fn whole_page(
    gateway: &TwsGateway,
    request: &BarsRequest<'_>,
    page: &ibapi::client::blocking::Subscription<HistoricalDataFrame>,
) -> Result<Vec<Bar>, Error> {
    let bars = first_bars(gateway, request, page)?;
    // Its last frame, without which leaving would cancel a finished request.
    let _ = page.next_timeout(Duration::from_secs(2));
    Ok(bars.iter().filter_map(bar).collect())
}

/// A bar of the program as the port has it.
fn bar(bar: &ibapi::market_data::historical::Bar) -> Option<Bar> {
    let stamp = match bar.date {
        BarTimestamp::DateTime(at) => Stamp::Instant(at.unix_timestamp() * 1000),
        BarTimestamp::Date(date) => {
            Stamp::Day(i64::from(date.to_julian_day()) - JULIAN_DAY_OF_EPOCH)
        }
    };
    Some(Bar {
        stamp,
        open: bar.open,
        high: bar.high,
        low: bar.low,
        close: bar.close,
        volume: bar.volume,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_replay_includes_a_completed_week_immediately_after_friday_close() {
        use local_charts_market_core::calendar::days_from_civil;
        use local_charts_market_core::market::{bucket::Grid, session::forex};
        let monday = days_from_civil(2026, 12, 14);
        let friday_close = forex::day_open_ms(monday + 5);
        let visible = |end, current| {
            visible_in_history(
                Stamp::Day(monday),
                Grid::Globex,
                Timeframe::WEEK_1,
                end,
                current,
            )
        };
        assert!(!visible(friday_close - 1, false));
        assert!(visible(friday_close, false));
        assert!(visible(friday_close - 1, true));
    }

    #[test]
    fn a_shorter_session_is_asked_for_more_days() {
        for (ticker, session, bars) in [
            ("2330@TWSE.TWD.12345", 270, 2_000),
            ("700@SEHK.HKD.12345", 330, 2_000),
            ("AAPL", 390, 4_000),
        ] {
            for length in [
                Timeframe::MINUTE_1,
                Timeframe::MINUTE_5,
                Timeframe::MINUTE_30,
            ] {
                let text = duration_for(ticker, length, bars, BarFeed::Regular).to_string();
                let days: i64 = text.strip_suffix(" D").unwrap().parse().unwrap();
                let per_day = session * 60_000 / length.nominal_ms();
                assert!(days * per_day >= bars as i64, "{ticker} {text}");
            }
        }
    }

    #[test]
    fn minute_bars_are_never_asked_more_than_a_year_of_days() {
        // A full page of an option's half hours reaches past a year of sessions.
        assert_eq!(
            duration(Timeframe::MINUTE_30, 6_000, BarFeed::Regular).to_string(),
            "365 D"
        );
    }

    #[test]
    fn daily_duration_rounds_calendar_years_up_without_over_fetching() {
        // 250 bars -> 357 calendar days (fits in days).
        assert_eq!(
            duration(Timeframe::DAY_1, 250, BarFeed::Regular).to_string(),
            "357 D"
        );
        // 500 bars -> 707 calendar days -> 2 Y (old `/ 250 + 1` over-fetched 3 Y).
        assert_eq!(
            duration(Timeframe::DAY_1, 500, BarFeed::Regular).to_string(),
            "2 Y"
        );
        // 700 bars -> 987 calendar days -> 3 Y (old `/ 250 + 1` over-fetched 4 Y).
        assert_eq!(
            duration(Timeframe::DAY_1, 700, BarFeed::Regular).to_string(),
            "3 Y"
        );
        // 300 bars -> 427 calendar days -> 2 Y.
        assert_eq!(
            duration(Timeframe::DAY_1, 300, BarFeed::Regular).to_string(),
            "2 Y"
        );
        // Long derived intervals can fill the entire 50,000-day base window.
        // Gateway refuses "200 Y". The cache and both reads must agree on the cap.
        for feed in [BarFeed::Regular, BarFeed::Extended, BarFeed::AdjustedLast] {
            assert_eq!(
                duration_for("SPY", Timeframe::DAY_1, continuous::MOST, feed).to_string(),
                "199 Y",
                "{feed:?}"
            );
            assert_eq!(days_back(continuous::MOST, feed), 199 * 365);
            assert_eq!(
                tail_duration(Timeframe::DAY_1, continuous::MOST, feed).to_string(),
                "199 Y"
            );
        }
        for (count, years) in [(49_500, 198), (49_750, 199), (49_751, 199)] {
            assert_eq!(days_back(count, BarFeed::Regular), years * 365);
        }
    }

    #[test]
    fn a_long_daily_page_is_never_short_for_the_holidays_in_it() {
        use local_charts_market_core::market::session::is_trading_day;
        let last = 20_815;
        for count in [2_000, 2_505, 4_000, 5_502, 6_000, 7_000, 8_000, 8_192] {
            let text = duration(Timeframe::DAY_1, count, BarFeed::Regular).to_string();
            let years: i64 = text.strip_suffix(" Y").unwrap().parse().unwrap();
            let sessions = (last - years * 365..=last)
                .filter(|day| is_trading_day(*day))
                .count();
            assert!(sessions >= count, "{count} asked as {text}: {sessions}");
            assert!(sessions < count * 9 / 8 + 252, "{count} asked as {text}");
        }
    }

    #[test]
    fn nothing_shorter_than_a_minute_is_asked_for() {
        // Those keep limits of their own, which the history queue does not know.
        for text in ["1s", "5s", "15s", "30s"] {
            let length = Timeframe::parse(text).unwrap();
            assert!(bar_size(length).is_err(), "{text}");
        }
    }

    #[test]
    fn international_listings_follow_their_own_market_hours_not_new_york() {
        // Wednesday 2026-12-16 01:30 UTC = 10:30 KST (KRX open) / Tue 20:30 EST (NY regular shut,
        // NY overnight open).
        let krx_open_ny_closed = 1_797_384_600_000;
        // Wednesday 2026-12-16 15:31:30 UTC = 10:31:30 EST (NY open) / Thu 00:31:30 KST (KRX shut).
        let ny_open_krx_closed = 1_797_435_090_000;
        // Saturday 2026-12-19 12:00 UTC: weekend everywhere.
        let saturday_utc = 1_797_681_600_000;
        // Thursday 2026-11-26 15:30 UTC = 10:30 EST: US Thanksgiving (US shut, Toronto open).
        let us_thanksgiving = 1_795_707_000_000;
        // Monday 2026-12-28 15:30 UTC = 10:30 EST: Canadian Boxing Day observed (Toronto shut, US open).
        let canada_boxing_day = 1_798_471_800_000;

        let krx = "000660@KRX.KRW.135790";
        let toronto = "RY@TSE.CAD.135791";
        let mexico = "AAPL@MEXI.MXN.38709041";

        // KRX open while New York is closed.
        assert!(is_trading_now(krx, BarFeed::Regular, krx_open_ny_closed));
        assert!(!is_trading_now(
            "AAPL",
            BarFeed::Regular,
            krx_open_ny_closed
        ));
        assert!(!is_trading_now(
            "AAPL",
            BarFeed::Extended,
            krx_open_ny_closed
        ));
        assert!(is_trading_now(
            "AAPL",
            BarFeed::Overnight,
            krx_open_ny_closed
        ));

        // New York open while KRX is closed.
        assert!(!is_trading_now(krx, BarFeed::Regular, ny_open_krx_closed));
        assert!(is_trading_now("AAPL", BarFeed::Regular, ny_open_krx_closed));
        assert!(is_trading_now(
            "AAPL",
            BarFeed::Extended,
            ny_open_krx_closed
        ));
        assert!(!is_trading_now(
            "AAPL",
            BarFeed::Overnight,
            ny_open_krx_closed
        ));

        // Toronto follows the TSX holiday calendar, not NYSE's.
        assert!(is_trading_now(toronto, BarFeed::Regular, us_thanksgiving));
        assert!(!is_trading_now("AAPL", BarFeed::Regular, us_thanksgiving));
        assert!(!is_trading_now(
            toronto,
            BarFeed::Regular,
            canada_boxing_day
        ));
        assert!(is_trading_now("AAPL", BarFeed::Regular, canada_boxing_day));

        // Unknown foreign venue uses weekday UTC rather than New York hours.
        assert!(is_trading_now(mexico, BarFeed::Regular, krx_open_ny_closed));
        assert!(!is_trading_now(mexico, BarFeed::Regular, saturday_utc));
        assert!(!is_trading_now(krx, BarFeed::Regular, saturday_utc));
        // Monday 2026-12-21 10:30 in Sydney is Sunday 23:30 UTC, and Saturday begins there at
        // Friday 13:00 UTC.
        let sydney = "BHP@ASX.AUD.4036812";
        assert!(is_trading_now(sydney, BarFeed::Regular, 1_797_809_400_000));
        assert!(!is_trading_now(mexico, BarFeed::Regular, 1_797_809_400_000));
        assert!(!is_trading_now(sydney, BarFeed::Regular, 1_797_609_600_000));
        assert!(!is_trading_now(sydney, BarFeed::Regular, saturday_utc));
        assert!(!is_trading_now(toronto, BarFeed::Regular, saturday_utc));
    }

    #[test]
    fn settlement_feeds_consistently_request_regular_trading_hours() {
        assert_eq!(
            trading_hours(BarFeed::FuturesSettlement),
            TradingHours::Regular
        );
        assert_eq!(
            trading_hours(BarFeed::ContinuousBackAdjustedSettlement),
            TradingHours::Regular
        );
        assert_eq!(
            trading_hours(BarFeed::ContinuousBackAdjusted),
            TradingHours::Extended
        );
        let mes = "MES@CME.USD.CONTFUT.9100003";
        assert_eq!(
            trading_hours_for(mes, BarFeed::ContinuousBackAdjustedSettlement),
            TradingHours::Regular
        );
        assert_eq!(
            trading_hours_for(mes, BarFeed::ContinuousBackAdjusted),
            TradingHours::Extended
        );
    }
}
