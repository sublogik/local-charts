//! Candles. IBKR's Web API answers at most a thousand bars and pushes none, so a series is read in
//! pages back from now and kept; of a kept one only the newest part is asked again, shortly after a
//! candle should have closed and now and then between.
//!
//! The venue takes a page shorter than it asked for as the start of the market's history. A page is
//! therefore short only when nothing older exists; a failure part of the way is a failure, and the
//! pages read before it are kept for the next attempt.

use super::endpoint::{Endpoint, HistoryQuery};
use super::lookup::Contract;
use super::{DesktopGateway, number};
use crate::service::wiring::gateway::is_trading_now;
use local_charts_market::ports::gateway::{Bar, BarFeed, BarsRequest, DesktopFault, Error, Stamp};
use local_charts_market_core::calendar::civil_from_days;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::ibkr_listing::{self, Kind, Listing};
use local_charts_market_core::market::option;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Timeframe};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
/// The most bars IBKR puts in an answer.
const MOST_BARS: usize = 1_000;
/// How long reading all the pages of one request may take.
const ALL_PAGES_WITHIN: Duration = Duration::from_secs(90);
/// How long a kept series stays when no chart asks for it, and how many are kept.
const KEPT_IDLE: Duration = Duration::from_secs(45);
const MOST_KEPT: usize = 40;
/// Pages that end in the past do not change. They are kept for a while: a chart, its studies and a
/// second attempt share them.
const PAGE_KEPT: Duration = Duration::from_secs(10 * 60);
const MOST_PAGES: usize = 64;
/// How long after its end a candle is read: IBKR needs a moment to finish it.
const SETTLES_MS: i64 = 2_000;
/// A shut market's candles are read again this often, should it have opened out of turn.
const SHUT_EVERY: Duration = Duration::from_secs(60);
/// The longest a market is shut between two sessions, with a holiday around a weekend.
const LONGEST_GAP_MS: i64 = 5 * DAY_MS;
/// How long after a session's known end a page still reaches: a closing auction prints later.
const AFTER_CLOSE_MS: i64 = HOUR_MS;
/// An option nobody traded for this long before a moment has no older candles worth looking for.
const OPTION_QUIET_MS: i64 = 90 * DAY_MS;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Unit {
    Hour,
    Day,
    Week,
    Month,
    Year,
}

/// How far back one question reaches, as IBKR writes it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Period(u32, Unit);

impl Period {
    fn text(self) -> String {
        let unit = match self.1 {
            Unit::Hour => "h",
            Unit::Day => "d",
            Unit::Week => "w",
            Unit::Month => "m",
            Unit::Year => "y",
        };
        format!("{}{unit}", self.0)
    }

    fn ms(self) -> i64 {
        let days = match self.1 {
            Unit::Hour => return i64::from(self.0) * HOUR_MS,
            Unit::Day => 1,
            Unit::Week => 7,
            Unit::Month => 30,
            Unit::Year => 365,
        };
        i64::from(self.0) * days * DAY_MS
    }

    /// How many bars of `length` it holds at the most when a day trades `session` milliseconds.
    fn holds(self, length: Timeframe, session: i64) -> usize {
        let days = match self.1 {
            Unit::Hour => {
                let traded = self.ms().min(session);
                return (traded / length.nominal_ms()) as usize;
            }
            Unit::Day => 1,
            Unit::Week => 5,
            Unit::Month => 21,
            Unit::Year => 250,
        };
        let days = days * self.0 as usize;
        if length == Timeframe::DAY_1 {
            days
        } else {
            days * (session / length.nominal_ms()) as usize
        }
    }

    fn half(self) -> Option<Self> {
        Some(match self {
            Self(1, Unit::Hour) => return None,
            // The longest in hours that IBKR's older table has.
            Self(1, Unit::Day) => Self(8, Unit::Hour),
            Self(1, Unit::Week) => Self(3, Unit::Day),
            Self(1, Unit::Month) => Self(2, Unit::Week),
            Self(1, Unit::Year) => Self(6, Unit::Month),
            Self(count, unit) => Self(count / 2, unit),
        })
    }
}

/// What a series is asked by.
pub(super) struct What<'a> {
    ticker: &'a str,
    length: Timeframe,
    feed: BarFeed,
    contract: Contract,
    grid: Grid,
    /// The milliseconds a day of it trades, for the length of a page.
    session: i64,
    midpoint: bool,
    has_volume: bool,
    /// A US share or option, whose hours are New York's and not in its id.
    plain: bool,
    /// Whether [`is_trading_now`] knows when it trades. For the rest it is a guess, which may put
    /// off a question but never decide which candles are asked for.
    hours_known: bool,
}

/// Whether the hours the app has for `listing` are its exchange's own.
fn knows_hours(listing: Listing<'_>) -> bool {
    match listing.kind {
        Kind::Crypto | Kind::Forex => true,
        Kind::Future => matches!(listing.exchange, "CME" | "CBOT" | "NYMEX" | "COMEX"),
        _ => listing.schedule().is_some() || listing.grid() == Grid::Toronto,
    }
}

impl<'a> What<'a> {
    fn new(request: &BarsRequest<'a>, contract: Contract) -> Self {
        let listing = ibkr_listing::parse(request.ticker);
        let day = request.length == Timeframe::DAY_1;
        let all_day = listing.is_some_and(|listing| listing.uses_extended_rth_off());
        let grid = match listing {
            // Its evening counts for the next date, as in the chart's own days of all hours.
            None if day && request.feed == BarFeed::Extended => Grid::Us24h,
            _ => DataSource::Ibkr.market_grid(request.ticker),
        };
        let session = if all_day {
            24 * HOUR_MS
        } else if request.feed == BarFeed::Overnight {
            8 * HOUR_MS
        } else if request.feed == BarFeed::Extended {
            16 * HOUR_MS
        } else {
            let schedule = listing.and_then(|listing| listing.schedule());
            schedule.map_or(390 * MINUTE_MS, |schedule| {
                let week = schedule.open_week();
                week.ms / week.days.max(1)
            })
        };
        Self {
            ticker: request.ticker,
            length: request.length,
            feed: request.feed,
            contract,
            grid,
            session,
            midpoint: listing.is_some_and(|listing| listing.uses_midpoint()),
            has_volume: listing.is_none_or(|listing| listing.has_volume()),
            plain: listing.is_none(),
            hours_known: listing.is_none_or(knows_hours),
        }
    }

    fn is_day(&self) -> bool {
        self.length == Timeframe::DAY_1
    }

    fn bar(&self) -> Result<&'static str, Error> {
        Ok(if self.length == Timeframe::MINUTE_1 {
            "1min"
        } else if self.length == Timeframe::MINUTE_5 {
            "5min"
        } else if self.length == Timeframe::MINUTE_15 {
            "15min"
        } else if self.length == Timeframe::MINUTE_30 {
            "30min"
        } else if self.is_day() {
            "1d"
        } else {
            return Err(Error::Malformed(format!(
                "no {} bars from Interactive Brokers",
                self.length.label()
            )));
        })
    }

    /// The periods to choose from, shortest first, and the one that is certain to be served: two of
    /// IBKR's tables disagree on how far back bars of a length may reach.
    fn periods(&self) -> (Vec<Period>, Period) {
        use Unit::{Day, Hour, Month, Week, Year};
        let regular = self.feed == BarFeed::Regular && self.session <= 16 * HOUR_MS;
        if self.is_day() {
            let year = Period(1, Year);
            return (
                vec![Period(1, Week), Period(1, Month), year, Period(3, Year)],
                year,
            );
        }
        if self.length == Timeframe::MINUTE_1 {
            return if self.session > 16 * HOUR_MS {
                (vec![Period(16, Hour)], Period(8, Hour))
            } else {
                (vec![Period(1, Day)], Period(1, Day))
            };
        }
        if self.length == Timeframe::MINUTE_5 {
            let wide = if regular {
                Period(1, Week)
            } else {
                Period(3, Day)
            };
            return (vec![Period(1, Day), wide], Period(1, Day));
        }
        let week = Period(1, Week);
        if self.length == Timeframe::MINUTE_15 {
            return (vec![Period(1, Day), week], week);
        }
        let wide = if regular {
            Period(1, Month)
        } else {
            Period(2, Week)
        };
        (vec![Period(1, Day), week, wide], week)
    }

    /// The part of a kept series that is asked again.
    fn tail(&self) -> Period {
        if self.is_day() {
            Period(1, Unit::Week)
        } else if self.length == Timeframe::MINUTE_1 {
            Period(1, Unit::Hour)
        } else {
            Period(1, Unit::Day)
        }
    }

    /// The trading date of a day's bar, which IBKR stamps with the moment its session opened.
    fn day_of(&self, at: i64) -> i64 {
        if at.rem_euclid(DAY_MS) == 0 {
            return at.div_euclid(DAY_MS);
        }
        let kind = ibkr_listing::parse(self.ticker).map(|listing| listing.kind);
        // Sydney opens at 23:00 UTC in its summer, for the date that begins an hour later.
        if self.grid == Grid::Utc
            && kind.is_some_and(|kind| kind != Kind::Crypto)
            && at.rem_euclid(DAY_MS) >= 21 * HOUR_MS
        {
            return at.div_euclid(DAY_MS) + 1;
        }
        self.grid.trading_day(at)
    }

    fn stamp(&self, at: i64) -> Stamp {
        if self.is_day() {
            Stamp::Day(self.day_of(at))
        } else {
            Stamp::Instant(at)
        }
    }

    fn bar_of(&self, raw: &Raw) -> Bar {
        Bar {
            stamp: self.stamp(raw.at),
            open: raw.open,
            high: raw.high,
            low: raw.low,
            close: raw.close,
            volume: raw.volume.filter(|_| self.has_volume && !self.midpoint),
        }
    }

    /// Whether the first bar of a page that ends at `end` may be cut by where its period begins: a
    /// period is so many hours or days before its end, which need not be where a bar begins. The
    /// first of a session is whole.
    fn may_be_cut(&self, first: i64, end: i64) -> bool {
        if self.is_day() {
            return true;
        }
        end.rem_euclid(self.length.nominal_ms()) != 0
            && (!self.hours_known || is_trading_now(self.ticker, self.feed, first - 1))
    }

    /// Whether an answer whose newest bar opened at `last` lacks what came after it up to `until`:
    /// at least one whole bar the market was open for.
    fn lacks_its_end(&self, last: i64, until: i64) -> bool {
        let step = self.length.nominal_ms();
        if self.is_day() {
            return until - last > LONGEST_GAP_MS;
        }
        let mut at = last + step;
        while at + step <= until {
            if !self.hours_known
                || at - last > LONGEST_GAP_MS
                || is_trading_now(self.ticker, self.feed, at)
            {
                return true;
            }
            at += step;
        }
        false
    }

    /// The moment to ask up to for what is before `end`. A US day of all hours is stamped with the
    /// UTC midnight of its date, where the day before it has an hour to trade still in winter.
    /// Asked up to there it would come without that hour.
    fn whole_before(&self, end: i64) -> i64 {
        let cuts = self.is_day()
            && self.plain
            && self.feed == BarFeed::Extended
            && end.rem_euclid(DAY_MS) == 0;
        end + if cuts { HOUR_MS } else { 0 }
    }

    /// Whether the bar at `at` is one the venue counts. It asks for so many bars of 04:00 to 20:00;
    /// the night's come on top.
    fn counts(&self, at: i64) -> bool {
        !self.plain
            || self.is_day()
            || self.feed != BarFeed::Extended
            || SessionMode::Extended.grid().is_trading(at)
    }

    /// `end`, or shortly after the market last traded before it: a page that ends in a weekend may
    /// hold nothing, which costs a question. Only where the hours are known, as nothing asks for
    /// what is stepped over.
    fn traded_before(&self, end: i64) -> i64 {
        if self.is_day() || !self.hours_known {
            return end;
        }
        let trades = |at: i64| is_trading_now(self.ticker, self.feed, at);
        if trades(end - 1) {
            return end;
        }
        let step = 30 * MINUTE_MS;
        let mut at = end.div_euclid(step) * step;
        while at > end - LONGEST_GAP_MS {
            if trades(at - 1) {
                return end.min(at + AFTER_CLOSE_MS);
            }
            at -= step;
        }
        end
    }
}

/// One bar of an answer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Raw {
    /// When it opened, in milliseconds since 1970.
    at: i64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: Option<f64>,
}

/// An answer to a question for bars.
#[derive(Debug)]
struct Page {
    /// Oldest first.
    bars: Vec<Raw>,
    /// The length of its bars in seconds, where it says.
    length: Option<i64>,
    /// How many bars came, before any was dropped.
    sent: usize,
}

fn read(answer: &Value) -> Result<Page, Error> {
    let data = answer["data"]
        .as_array()
        .ok_or_else(|| Error::Malformed("data".to_owned()))?;
    // Volumes come divided by this, in shares or in hundreds of them.
    let factor = number(&answer["volumeFactor"])
        .filter(|factor| factor.is_finite() && *factor > 0.0)
        .unwrap_or(1.0);
    let mut bars: Vec<Raw> = data
        .iter()
        .filter_map(|row| {
            let at = number(&row["t"]).filter(|at| *at > 0.0)? as i64;
            // The text says Unix time, and every example is in milliseconds.
            let at = if at < 100_000_000_000 { at * 1_000 } else { at };
            let raw = Raw {
                at,
                open: number(&row["o"])?,
                high: number(&row["h"])?,
                low: number(&row["l"])?,
                close: number(&row["c"])?,
                volume: number(&row["v"])
                    .map(|volume| volume * factor)
                    .filter(|volume| volume.is_finite() && *volume >= 0.0),
            };
            let prices = [raw.open, raw.high, raw.low, raw.close];
            (prices.iter().all(|price| price.is_finite()) && raw.high >= raw.low).then_some(raw)
        })
        .collect();
    bars.sort_by_key(|bar| bar.at);
    bars.dedup_by_key(|bar| bar.at);
    Ok(Page {
        bars,
        length: number(&answer["barLength"]).map(|seconds| seconds as i64),
        sent: data.len(),
    })
}

/// `YYYYMMDD-hh:mm:ss` in UTC.
fn moment(ms: i64) -> String {
    let seconds = ms.div_euclid(1_000);
    let (days, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}:{:02}:{:02}",
        second / 3_600,
        second / 60 % 60,
        second % 60
    )
}

type SeriesKey = (String, Timeframe, BarFeed);
type PageKey = (i64, Timeframe, BarFeed, Period, i64);

/// A series some chart keeps asking for.
struct Series {
    touched: Mutex<Instant>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// By the moment IBKR stamps them with.
    bars: BTreeMap<i64, Raw>,
    /// How many were asked for: a chart that wants more reads the series again.
    asked: usize,
    /// When it was last read.
    read: Option<(Instant, i64)>,
}

#[derive(Default)]
pub(super) struct Kept {
    series: Mutex<HashMap<SeriesKey, Arc<Series>>>,
    pages: Mutex<HashMap<PageKey, (Instant, Arc<Page>)>>,
    /// The lengths and feeds whose longer periods IBKR did not serve.
    narrow: Mutex<HashSet<(Timeframe, BarFeed)>>,
}

impl Kept {
    pub(super) fn clear(&self) {
        lock(&self.series).clear();
        lock(&self.pages).clear();
        lock(&self.narrow).clear();
    }

    /// Drops what was read of a series before `since`, so that the next request reads it afresh.
    pub(super) fn expire(&self, ticker: &str, length: Timeframe, since: Instant) {
        lock(&self.series).retain(|key, series| {
            key.0 != ticker
                || key.1 != length
                // One that is being read now is being read afresh.
                || series.held.try_lock().is_ok_and(|held| {
                    held.read.is_none_or(|(at, _)| at >= since)
                })
        });
        lock(&self.pages).retain(|_, (at, _)| *at >= since);
    }

    /// The series, made if there is none, and how many are in use.
    fn series(&self, key: SeriesKey) -> (Arc<Series>, usize) {
        let now = Instant::now();
        let mut all = lock(&self.series);
        all.retain(|held, series| {
            *held == key || now.duration_since(*lock(&series.touched)) < KEPT_IDLE
        });
        if all.len() >= MOST_KEPT
            && !all.contains_key(&key)
            && let Some(oldest) = all
                .iter()
                .min_by_key(|(_, series)| *lock(&series.touched))
                .map(|(key, _)| key.clone())
        {
            all.remove(&oldest);
        }
        let series = all.entry(key).or_insert_with(|| {
            Arc::new(Series {
                touched: Mutex::new(now),
                held: Mutex::default(),
            })
        });
        *lock(&series.touched) = now;
        (Arc::clone(series), all.len())
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        lock(&self.series).len()
    }
}

/// Whether a series last read at `read_ms` is asked again: a candle has ended since, or the last
/// read is `every` ago.
fn is_due(what: &What<'_>, read: (Instant, i64), kept: usize, now: Instant, now_ms: i64) -> bool {
    let since = now.saturating_duration_since(read.0);
    let trades = |at: i64| is_trading_now(what.ticker, what.feed, at);
    // The last candle of a session is finished once it is shut.
    if !trades(now_ms) && !trades(read.1 - SETTLES_MS) {
        return since >= SHUT_EVERY;
    }
    let candle = |at: i64| (at - SETTLES_MS).div_euclid(what.length.nominal_ms());
    if !what.is_day() && candle(now_ms) > candle(read.1) {
        return true;
    }
    since >= Duration::from_secs(15.max(3 * kept as u64))
}

pub(super) fn bars(gateway: &DesktopGateway, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error> {
    if request.feed == BarFeed::AdjustedLast {
        return Err(Error::Desktop(DesktopFault::AdjustedHistory));
    }
    if DataSource::Ibkr.is_continuous_future(request.ticker) {
        return Err(Error::Desktop(DesktopFault::ContinuousFuture));
    }
    let contract = gateway.contract(request.ticker)?;
    let what = What::new(request, contract);
    what.bar()?;
    let now = gateway.now_ms();
    let before = request.before_ms;
    let rows = match before {
        Some(before) if before < now => pages(gateway, &what, request.count, Some(before))?,
        _ => newest(gateway, &what, request.count)?,
    };
    let opened = |bar: &Bar| bar.stamp.open_ms(what.grid);
    let mut bars: Vec<Bar> = rows.iter().map(|raw| what.bar_of(raw)).collect();
    if let Some(before) = before {
        bars.retain(|bar| opened(bar).is_some_and(|open| open < before));
    }
    bars.dedup_by_key(|bar| opened(bar));
    Ok(bars)
}

fn newest(gateway: &DesktopGateway, what: &What<'_>, count: usize) -> Result<Vec<Raw>, Error> {
    let key = (what.ticker.to_owned(), what.length, what.feed);
    let (series, kept) = gateway.kept.series(key);
    // Charts of the same series wait for the one that reads it.
    let mut held = lock(&series.held);
    let now_ms = gateway.now_ms();
    match held.read {
        Some(read) if held.asked >= count => {
            if is_due(what, read, kept, Instant::now(), now_ms)
                && !refresh(gateway, what, &mut held)?
            {
                // What was read does not reach back to what is held.
                read_whole(gateway, what, &mut held, count)?;
            }
        }
        _ => read_whole(gateway, what, &mut held, count)?,
    }
    let mut rows: Vec<Raw> = held.bars.values().copied().collect();
    if let (Some(last), Some((_, read_ms))) = (rows.last_mut(), held.read) {
        follow_price(gateway, what, last, read_ms);
    }
    Ok(rows)
}

fn read_whole(
    gateway: &DesktopGateway,
    what: &What<'_>,
    held: &mut Held,
    count: usize,
) -> Result<(), Error> {
    let count = count.max(held.asked);
    let read = (Instant::now(), gateway.now_ms());
    let rows = pages(gateway, what, count, None)?;
    held.bars = rows.into_iter().map(|raw| (raw.at, raw)).collect();
    held.asked = count;
    held.read = Some(read);
    Ok(())
}

/// Reads the newest part again. `false` when it does not meet what is held.
fn refresh(gateway: &DesktopGateway, what: &What<'_>, held: &mut Held) -> Result<bool, Error> {
    let read = (Instant::now(), gateway.now_ms());
    let Some(last) = held.bars.keys().next_back().copied() else {
        return Ok(false);
    };
    let tail = what.tail();
    let away = read.1 - last;
    // A chart that was away for a while needs more than the usual end.
    let period = if what.is_day() || away < tail.ms() * 3 / 4 {
        tail
    } else {
        *what.periods().0.last().unwrap_or(&tail)
    };
    let (page, _) = page(gateway, what, period, None)?;
    let rows = &page.bars;
    let cut = |first: &Raw| rows.len() > 1 && what.may_be_cut(first.at, read.1);
    if rows
        .first()
        .is_some_and(|first| first.at > last || (first.at == last && cut(first)))
    {
        return Ok(false);
    }
    for (at, raw) in rows.iter().enumerate() {
        if at == 0 && cut(raw) {
            continue;
        }
        held.bars.insert(raw.at, *raw);
    }
    held.read = Some(read);
    Ok(true)
}

/// Moves the forming candle with the prices that came since it was read. What is held stays as
/// IBKR sent it, and a price never begins a candle.
fn follow_price(gateway: &DesktopGateway, what: &What<'_>, last: &mut Raw, read_ms: i64) {
    if what.is_day() && (!what.grid.is_forex_day() || what.feed.is_settlement()) {
        // A stock day's hours or a futures daily settlement bar are not moved by live last trades.
        return;
    }
    let ends = if what.is_day() {
        what.grid.next_bucket_start_ms(what.length, last.at)
    } else {
        last.at + what.length.nominal_ms()
    };
    for (at, price) in gateway.lines.prices_since(what.ticker, read_ms) {
        if (last.at..ends).contains(&at) {
            last.high = last.high.max(price);
            last.low = last.low.min(price);
            last.close = price;
        }
    }
}

fn is_no_data(error: &Error) -> bool {
    matches!(error, Error::Refused { code: 162, .. })
}

/// The newest `count` bars before `before`, oldest first, or fewer where the history begins.
fn pages(
    gateway: &DesktopGateway,
    what: &What<'_>,
    count: usize,
    before: Option<i64>,
) -> Result<Vec<Raw>, Error> {
    let began = Instant::now();
    let epoch = gateway.queue.epoch();
    let now = gateway.now_ms();
    let mut held: BTreeMap<i64, Raw> = BTreeMap::new();
    let mut counted = 0;
    // A page ends where a bar does: the last one would be cut otherwise.
    let step = what.length.nominal_ms();
    let mut end = before.map(|before| {
        if what.is_day() {
            before
        } else {
            (before + step - 1).div_euclid(step) * step
        }
    });
    // The nights reach back over the dates the day's bars do, however few they hold.
    let nights_from = (what.feed == BarFeed::Overnight).then(|| {
        let days = count as i64 * what.length.nominal_ms() / (16 * HOUR_MS) + 1;
        before.unwrap_or(now) - (days * 7 / 5 + 3) * DAY_MS
    });
    let mut quiet: Option<Quiet> = None;
    loop {
        let enough = match nights_from {
            Some(from) => end.is_some_and(|end| end <= from),
            None => counted >= count,
        };
        if enough {
            break;
        }
        if began.elapsed() > ALL_PAGES_WITHIN {
            return Err(Error::TimedOut);
        }
        end = end.map(|end| what.traded_before(end));
        // One more than is wanted, for the one that may be cut.
        let wanted = count - counted.min(count) + usize::from(end.is_none());
        // After an empty page of days the widest there is says whether any are older.
        let wanted = if quiet.is_some() && what.is_day() {
            usize::MAX
        } else {
            wanted
        };
        let until = end.map(|end| what.whole_before(end).min(now));
        let (page, period) = page(gateway, what, choose(gateway, what, wanted), until)?;
        if gateway.queue.epoch() != epoch {
            return Err(Error::ConnectionLost);
        }
        let from = end.unwrap_or(now);
        let mut oldest = None;
        let rows = &page.bars;
        // The next page brings the first again if it may be cut. Alone it is all there is.
        let cut = end.is_none()
            && rows.len() > 1
            && rows
                .first()
                .is_some_and(|first| what.may_be_cut(first.at, from));
        for raw in &rows[usize::from(cut)..] {
            let open = what.stamp(raw.at).open_ms(what.grid);
            if before.is_some_and(|before| open.is_none_or(|open| open >= before))
                || held.contains_key(&raw.at)
            {
                continue;
            }
            oldest = Some(oldest.map_or(raw.at, |oldest: i64| oldest.min(raw.at)));
            held.insert(raw.at, *raw);
            counted += usize::from(what.counts(raw.at));
        }
        if let Some(oldest) = oldest {
            quiet = None;
            end = Some(oldest.min(from));
            continue;
        }
        // Nothing traded from here to where the page ended, and nothing more is known.
        let step = if what.is_day() { 1 } else { step };
        let reached = (until.unwrap_or(now) - period.ms() + step - 1).div_euclid(step) * step;
        end = Some(reached);
        if what.is_day() || what.feed == BarFeed::Overnight {
            // Two in a row are the start of the history. The nights end by themselves, and a share
            // that trades on none is not looked for on each.
            if quiet.is_some() {
                break;
            }
            quiet = Some(Quiet { from, traded: None });
            continue;
        }
        let run = quiet.get_or_insert(Quiet { from, traded: None });
        if let Some(traded) = run.traded {
            if reached > traded.at {
                continue;
            }
            // All of a time that is said to have traded was read, and there are no bars of this
            // length: IBKR keeps them for fewer years. A day the older bars held began in says
            // nothing, as they are what traded in it.
            if traded.at + traded.lasts <= run.from {
                break;
            }
        }
        run.traded = last_traded(gateway, what, reached)?;
        let Some(traded) = run.traded else { break };
        end = Some(reached.min(traded.at + traded.lasts));
    }
    Ok(held.into_values().collect())
}

/// A run of empty pages.
struct Quiet {
    /// Where the first of them ended.
    from: i64,
    /// The newest time before them that longer bars say something traded in.
    traded: Option<Traded>,
}

#[derive(Clone, Copy)]
struct Traded {
    at: i64,
    lasts: i64,
}

/// The newest longer bar that opened before `end`, for pages of minutes that came back empty: a
/// closure, or a market few trade, can be quiet for longer than a page. `None` when there is none.
fn last_traded(
    gateway: &DesktopGateway,
    what: &What<'_>,
    end: i64,
) -> Result<Option<Traded>, Error> {
    // An option has no bars of a day.
    let option = option::parse(what.ticker).is_some();
    let length = if option {
        Timeframe::MINUTE_30
    } else {
        Timeframe::DAY_1
    };
    let longer = What {
        length,
        contract: what.contract.clone(),
        ..*what
    };
    let period = if option {
        choose(gateway, &longer, usize::MAX)
    } else {
        Period(1, Unit::Year)
    };
    let mut until = end;
    loop {
        let (page, period) = page(gateway, &longer, period, Some(until))?;
        if let Some(bar) = page.bars.iter().rev().find(|bar| bar.at < end) {
            return Ok(Some(Traded {
                at: bar.at,
                lasts: length.nominal_ms(),
            }));
        }
        until -= period.ms();
        if !option || end - until >= OPTION_QUIET_MS {
            return Ok(None);
        }
    }
}

/// The shortest period that holds `count` bars, else the longest.
fn choose(gateway: &DesktopGateway, what: &What<'_>, count: usize) -> Period {
    let (periods, sure) = what.periods();
    let widest = *periods.last().unwrap_or(&sure);
    let period = periods
        .into_iter()
        .find(|period| period.holds(what.length, what.session) >= count)
        .unwrap_or(widest);
    let narrow = lock(&gateway.kept.narrow).contains(&(what.length, what.feed));
    if narrow && period.ms() > sure.ms() {
        sure
    } else {
        period
    }
}

/// One answer, in the bars that were asked for, and the period it is of. No data is an empty one.
fn page(
    gateway: &DesktopGateway,
    what: &What<'_>,
    mut period: Period,
    end: Option<i64>,
) -> Result<(Arc<Page>, Period), Error> {
    let (_, sure) = what.periods();
    let mut fell_back = false;
    loop {
        // One that has not ended yet changes.
        let past = end.filter(|end| *end <= gateway.now_ms());
        let key = past.map(|end| (what.contract.conid, what.length, what.feed, period, end));
        if let Some(key) = &key
            && let Some((at, page)) = lock(&gateway.kept.pages).get(key)
            && at.elapsed() < PAGE_KEPT
        {
            return Ok((Arc::clone(page), period));
        }
        let ask = Endpoint::History(HistoryQuery {
            conid: what.contract.conid,
            exchange: if what.feed == BarFeed::Overnight {
                "OVERNIGHT".to_owned()
            } else {
                what.contract.exchange.clone()
            },
            period: period.text(),
            bar: what.bar()?,
            end: end.map(moment),
            outside_rth: !(what.feed == BarFeed::Regular || what.feed.is_settlement())
                || (what.session > 16 * HOUR_MS && !what.feed.is_settlement()),
            midpoint: what.midpoint,
        });
        let epoch = gateway.queue.epoch();
        let answer = gateway
            .queue
            .ask(ask, what.ticker)
            .and_then(|value| read(&value));
        let answer = match answer {
            Err(error) if is_no_data(&error) => Ok(Page {
                bars: Vec::new(),
                length: None,
                sent: 0,
            }),
            answer => answer,
        };
        let refused = matches!(
            &answer,
            Err(Error::Refused {
                code: 400 | 500,
                ..
            })
        );
        if refused && what.feed == BarFeed::Overnight {
            // The other half of a day of all hours: the venue then offers the hours without it.
            return Err(Error::Refused {
                code: 354,
                message: "the overnight venue refused the request".to_owned(),
            });
        }
        let other_bars = answer.as_ref().is_ok_and(|page| {
            page.length
                .is_some_and(|length| length * 1_000 != what.length.nominal_ms())
        });
        if refused || other_bars {
            if !fell_back && period != sure {
                fell_back = true;
                lock(&gateway.kept.narrow).insert((what.length, what.feed));
                period = sure;
                continue;
            }
            answer?;
            return Err(Error::Malformed("barLength".to_owned()));
        }
        let page = Arc::new(answer?);
        // A full answer that ends before it was asked to may have been cut at the wrong end. A
        // shorter period is never full, and only costs a question where it was not.
        let until = end.unwrap_or_else(|| gateway.now_ms());
        if page.sent >= MOST_BARS
            && page
                .bars
                .last()
                .is_some_and(|last| what.lacks_its_end(last.at, until))
            && let Some(half) = period.half()
        {
            period = half;
            continue;
        }
        if let Some(key) = key
            && gateway.queue.epoch() == epoch
        {
            let mut pages = lock(&gateway.kept.pages);
            pages.retain(|_, (at, _)| at.elapsed() < PAGE_KEPT);
            if pages.len() >= MOST_PAGES
                && let Some(oldest) = pages
                    .iter()
                    .min_by_key(|(_, (at, _))| *at)
                    .map(|(key, _)| *key)
            {
                pages.remove(&oldest);
            }
            pages.insert(key, (Instant::now(), Arc::clone(&page)));
        }
        return Ok((page, period));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::calendar::days_from_civil;
    use serde_json::json;

    fn what(ticker: &str, length: Timeframe, feed: BarFeed) -> What<'_> {
        let request = BarsRequest {
            feed,
            ticker,
            length,
            before_ms: None,
            count: 1,
        };
        let contract = Contract {
            conid: 1,
            exchange: "SMART".to_owned(),
        };
        What::new(&request, contract)
    }

    /// IBKR's own example of an answer, and what its text allows besides.
    #[test]
    fn the_documented_answer_reads_as_real_prices_in_shares() {
        let answer = json!({
            "symbol":"AAPL","priceFactor":100,"volumeFactor":100,"barLength":86400,
            "high":"21394/2666/0","points":1,
            "data":[
                {"o":212.0,"c":213.0,"h":214.0,"l":211.0,"v":1.5,"t":1_747_315_800},
                {"o":210.9,"c":212.3,"h":213.9,"l":210.6,"v":266_616.18,"t":1_747_229_400_000_i64},
                {"o":1,"c":1,"h":1,"l":2,"v":1,"t":1_747_402_200_000_i64},
                {"o":null,"c":1,"h":1,"l":1,"v":1,"t":1_747_402_200_000_i64},
            ]
        });
        let page = read(&answer).unwrap();
        assert_eq!((page.sent, page.length), (4, Some(86_400)));
        assert_eq!(page.bars.len(), 2, "a bar without its prices is no bar");
        let (first, second) = (page.bars[0], page.bars[1]);
        assert_eq!((first.open, first.close), (210.9, 212.3));
        assert_eq!(first.volume, Some(26_661_618.0));
        assert_eq!(second.at - first.at, DAY_MS, "seconds are read too");
        let days = what("AAPL", Timeframe::DAY_1, BarFeed::Regular);
        assert_eq!(
            days.bar_of(&first).stamp,
            Stamp::Day(days_from_civil(2025, 5, 14))
        );
        let bare = json!({"data":[{"o":1,"c":1,"h":1,"l":1,"v":7,"t":1_747_229_400_000_i64}]});
        assert_eq!(read(&bare).unwrap().bars[0].volume, Some(7.0));
        assert!(matches!(read(&json!({})), Err(Error::Malformed(field)) if field == "data"));
    }

    #[test]
    fn a_day_belongs_to_the_date_its_session_trades_on() {
        let at = |year, month, day, hour, minute| {
            days_from_civil(year, month, day) * DAY_MS + hour * HOUR_MS + minute * MINUTE_MS
        };
        for (ticker, feed, opened, date) in [
            // 09:30 New York.
            (
                "AAPL",
                BarFeed::Regular,
                at(2025, 5, 14, 13, 30),
                (2025, 5, 14),
            ),
            (
                "AAPL",
                BarFeed::Extended,
                at(2026, 12, 21, 9, 0),
                (2026, 12, 21),
            ),
            // 21:00 New York on Sunday, for Monday.
            (
                "AAPL",
                BarFeed::Extended,
                at(2026, 12, 21, 2, 0),
                (2026, 12, 21),
            ),
            // Sunday 18:00 New York is Monday's session.
            (
                "ESH7@CME.USD.FUT.11",
                BarFeed::Extended,
                at(2026, 12, 20, 23, 0),
                (2026, 12, 21),
            ),
            (
                "EUR.USD@IDEALPRO.USD.CASH.12",
                BarFeed::Extended,
                at(2026, 12, 20, 22, 15),
                (2026, 12, 21),
            ),
            // Tokyo opens at midnight UTC.
            (
                "7203@TSEJ.JPY.13",
                BarFeed::Regular,
                at(2026, 12, 21, 0, 0),
                (2026, 12, 21),
            ),
            // Sydney opens at 23:00 UTC in summer and at midnight in winter.
            (
                "BHP@ASX.AUD.14",
                BarFeed::Regular,
                at(2026, 12, 20, 23, 0),
                (2026, 12, 21),
            ),
            (
                "BHP@ASX.AUD.14",
                BarFeed::Regular,
                at(2026, 7, 6, 0, 0),
                (2026, 7, 6),
            ),
            (
                "BTC@PAXOS.USD.CRYPTO.15",
                BarFeed::Extended,
                at(2026, 12, 20, 23, 0),
                (2026, 12, 20),
            ),
        ] {
            let days = what(ticker, Timeframe::DAY_1, feed);
            let (year, month, day) = date;
            assert_eq!(
                days.stamp(opened),
                Stamp::Day(days_from_civil(year, month, day)),
                "{ticker}"
            );
        }
        let minutes = what("AAPL", Timeframe::MINUTE_1, BarFeed::Regular);
        assert_eq!(
            minutes.stamp(1_747_229_400_000),
            Stamp::Instant(1_747_229_400_000)
        );
    }

    #[test]
    fn a_kept_series_is_asked_again_when_a_candle_ends_and_seldom_otherwise() {
        let minutes = what("AAPL", Timeframe::MINUTE_1, BarFeed::Regular);
        let open = days_from_civil(2026, 12, 21) * DAY_MS + 15 * HOUR_MS;
        let now = Instant::now() + 600 * Duration::from_secs(1);
        let due = |read_ms: i64, now_ms: i64, kept| {
            let ago = Duration::from_millis((now_ms - read_ms) as u64);
            is_due(&minutes, (now - ago, read_ms), kept, now, now_ms)
        };
        let read = open + 10_000;
        assert!(!due(read, read + 14_000, 1));
        assert!(due(read, read + 15_000, 1));
        assert!(
            !due(read, open + 39_000, 10),
            "ten charts: every 30 seconds"
        );
        assert!(due(read, open + 40_000, 10));
        assert!(!due(open + 50_000, open + 61_900, 10));
        assert!(
            due(open + 50_000, open + 62_000, 10),
            "two seconds after the candle"
        );
        let shut = days_from_civil(2026, 12, 21) * DAY_MS + 21 * HOUR_MS;
        assert!(
            due(shut - 5_000, shut + 2_000, 10),
            "the last candle of the day"
        );
        assert!(!due(shut + 2_000, shut + 60_000, 1));
        assert!(due(shut + 2_000, shut + 62_000, 1));
    }

    #[test]
    fn a_moment_is_written_as_ibkr_reads_it() {
        assert_eq!(moment(1_747_229_400_000), "20250514-13:30:00");
        assert_eq!(moment(1_747_229_459_999), "20250514-13:30:59");
    }

    #[test]
    fn settlement_daily_bar_is_not_moved_by_live_last_trades() {
        use super::super::{Access, Limits, Settings};
        let ticker = "MESH7@CME.USD.FUT.9100003";
        let open = days_from_civil(2026, 12, 21) * DAY_MS - HOUR_MS; // Sunday 18:00 ET = Globex Mon open
        let gateway = DesktopGateway::new(
            Limits::default(),
            || Access::new(&Settings::default(), None),
            move || open + 2 * HOUR_MS,
        );
        gateway.lines.push_test_price(ticker, open + HOUR_MS, 6100.0);

        let initial = Raw {
            at: open,
            open: 6000.0,
            high: 6010.0,
            low: 5995.0,
            close: 6002.5,
            volume: Some(5000.0),
        };

        let mut settled = initial;
        let settlement_what = what(ticker, Timeframe::DAY_1, BarFeed::FuturesSettlement);
        follow_price(&gateway, &settlement_what, &mut settled, open);
        assert_eq!(
            settled.close, initial.close,
            "settlement close must never be overwritten by live last trades"
        );
        assert_eq!(settled.high, initial.high);
        assert_eq!(settled.low, initial.low);

        let mut last_trade = initial;
        let extended_what = what(ticker, Timeframe::DAY_1, BarFeed::Extended);
        follow_price(&gateway, &extended_what, &mut last_trade, open);
        assert_eq!(last_trade.close, 6100.0);
        assert_eq!(last_trade.high, 6100.0);
    }
}
