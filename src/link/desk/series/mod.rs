//! One market at one interval and session, as every phone that shows it reads it.
//!
//! No list of events is kept. Each candle knows the revision at which it last changed, so what a phone
//! has missed is the candles above the revision it holds, however long it was away or slow to read.

use crate::link::wire;
use crate::link::wire::pc::{About, Candle, Code, FeedState, ToPhone};
use crate::link::wire::phone::Have;
use local_charts_market::ports::gateway::Stamp;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::ibkr_listing;
use local_charts_market_core::market::session::clock::Hours;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::time::{Duration, Instant};

/// Candles kept of a series.
pub(super) const KEPT: usize = 1_000;
/// How long after a phone stopped showing a series its request is sure to be kept.
const WARM: Duration = Duration::from_secs(30);
const DAY_MS: i64 = 86_400_000;

/// What a series is of: the market with the hours it is shown in, and the interval.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::link) struct Key {
    pub market: VenueSymbol,
    pub timeframe: Timeframe,
}

impl Key {
    /// The time a phone is given for the candle that opens at `open_ms`. From a day up that is midnight
    /// UTC of its trading date, whatever clock the exchange keeps.
    pub(in crate::link) fn sent_ms(&self, open_ms: i64) -> i64 {
        if self.timeframe.is_intraday() {
            return open_ms;
        }
        self.market.grid().trading_day(open_ms) * DAY_MS
    }

    /// [`Self::sent_ms`] the other way.
    pub(super) fn open_ms(&self, sent_ms: i64) -> Option<i64> {
        if self.timeframe.is_intraday() {
            return Some(sent_ms);
        }
        Stamp::Day(sent_ms.div_euclid(DAY_MS)).open_ms(self.market.grid())
    }

    /// The candles a phone is sent of `held`: finite, in order, each time once.
    pub(super) fn sent(&self, held: &[Kline]) -> Vec<Candle> {
        let has_volume =
            ibkr_listing::parse(self.market.as_str()).is_none_or(|listing| listing.has_volume());
        let mut sent: Vec<Candle> = Vec::with_capacity(held.len());
        for candle in held {
            let prices = [candle.open, candle.high, candle.low, candle.close];
            let t = self.sent_ms(candle.open_time);
            if prices.iter().any(|price| !price.is_finite())
                || sent.last().is_some_and(|last| last.0 >= t)
            {
                continue;
            }
            let volume = Some(candle.volume).filter(|volume| has_volume && volume.is_finite());
            sent.push(Candle(
                t,
                candle.open,
                candle.high,
                candle.low,
                candle.close,
                volume,
            ));
        }
        sent
    }

    /// The IANA time zone its intraday candles are labelled in.
    fn zone(&self) -> &'static str {
        if let Grid::Zoned(zone) = self.market.grid() {
            return zone.name;
        }
        match Hours::for_market(DataSource::Ibkr, self.market.as_str()).map(Hours::zone) {
            // The clock the western European exchanges share has no name of its own there.
            Some("CET/CEST") => "Europe/Berlin",
            Some(zone) => zone,
            None => "UTC",
        }
    }

    /// When the trading day of the intraday candle that opens at `open_ms` began. A phone counts the day's
    /// change from the last price before it, and cannot work it out: a future's day opens the evening
    /// before. `None` where the exchange's day is not known.
    fn day_ms(&self, open_ms: i64) -> Option<i64> {
        if !self.timeframe.is_intraday() {
            return None;
        }
        self.market.grid().day_start_ms(open_ms).or_else(|| {
            let hours = Hours::for_market(DataSource::Ibkr, self.market.as_str())?;
            Some(hours.midnight_ms(open_ms))
        })
    }

    /// How late a price is that the account has no live data for.
    pub(super) fn delay_s(&self) -> u64 {
        crate::service::ibkr::delay_of(self.market.as_str()).as_secs()
    }
}

/// How a series is doing, as `feed` says it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::link) struct Feed {
    pub state: FeedState,
    pub last: Option<i64>,
    pub open: Option<bool>,
    pub delay_s: Option<u64>,
    pub code: Option<Code>,
    pub retry_ms: Option<u64>,
}

impl Feed {
    /// Whether `other` says something else than when the last data came.
    pub(in crate::link) fn differs(&self, other: &Self) -> bool {
        Self {
            last: None,
            ..*self
        } != Self {
            last: None,
            ..*other
        }
    }

    /// Whether it failed in a way that is not tried again by itself.
    fn is_final(&self) -> bool {
        self.state == FeedState::Error && self.retry_ms.is_none()
    }

    pub(in crate::link) fn message(self, sub: u32) -> ToPhone {
        ToPhone::Feed {
            sub,
            state: self.state,
            last: self.last,
            open: self.open,
            delay_s: self.delay_s,
            code: self.code,
            retry_ms: self.retry_ms,
        }
    }
}

struct Row {
    candle: Candle,
    /// The revision at which it last changed.
    rev: u64,
}

/// What the phones read. The desk alone writes it.
pub(in crate::link) struct Series {
    key: Key,
    epoch: String,
    rev: u64,
    /// This epoch began because earlier candles were rewritten.
    reset: bool,
    rows: Vec<Row>,
    /// The highest revision of a candle that no longer fits: a phone behind it cannot catch up.
    dropped: u64,
    older: bool,
    about: About,
    feed: Feed,
    /// A phone has asked for it and the desk has not looked since: a failure from before is no answer.
    asked: bool,
    /// When a phone last showed it.
    shown: Option<Instant>,
}

impl Series {
    pub(super) fn new(key: Key, older: bool) -> Self {
        Self {
            key,
            epoch: String::new(),
            rev: 0,
            reset: false,
            rows: Vec::new(),
            dropped: 0,
            older,
            about: About::default(),
            feed: Feed::default(),
            asked: false,
            shown: None,
        }
    }

    pub(in crate::link) fn feed(&self) -> Feed {
        self.feed
    }

    /// A phone asks for it. What failed for good is asked about again, and the phone is not told the
    /// old answer meanwhile.
    pub(super) fn ask(&mut self) {
        self.asked = true;
        if self.feed.is_final() {
            self.feed = Feed {
                state: self.unread(),
                last: self.feed.last,
                open: self.feed.open,
                delay_s: self.feed.delay_s,
                ..Feed::default()
            };
        }
    }

    /// The desk has seen that it was asked for.
    pub(super) fn heed(&mut self) {
        self.asked = false;
    }

    /// How it stands while nothing keeps it current.
    pub(super) fn unread(&self) -> FeedState {
        if self.rows.is_empty() {
            FeedState::Loading
        } else {
            FeedState::Quiet
        }
    }

    pub(super) fn show(&mut self, now: Instant) {
        self.shown = Some(now);
    }

    /// Whether the program still has the request behind it, so showing it again asks for nothing new.
    pub(super) fn is_warm(&self, now: Instant) -> bool {
        !self.rows.is_empty()
            && !self.feed.is_final()
            && self
                .shown
                .is_some_and(|at| now.saturating_duration_since(at) < WARM)
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(super) fn about(&self) -> &About {
        &self.about
    }

    /// Notes what the market is called. A snapshot says it, so a phone that has one gets another: the
    /// candles are the same and it keeps its older ones. Returns whether the phones have something new.
    pub(super) fn set_about(&mut self, about: About) -> bool {
        if self.about == about {
            return false;
        }
        self.about = about;
        if self.rows.is_empty() {
            return false;
        }
        let candles = self.rows.iter().map(|row| row.candle).collect();
        self.begin(candles, false);
        true
    }

    /// Returns whether the phones have something new to be told.
    pub(super) fn set_feed(&mut self, feed: Feed) -> bool {
        if self.asked && feed.is_final() {
            return false;
        }
        std::mem::replace(&mut self.feed, feed) != feed
    }

    /// Brings the series to `candles`. `rewritten` when what was held no longer stands. Returns
    /// whether anything changed.
    pub(super) fn put(&mut self, candles: Vec<Candle>, rewritten: bool) -> bool {
        let Some(first) = self.rows.first().map(|row| row.candle.0) else {
            if candles.is_empty() {
                return false;
            }
            self.begin(candles, false);
            return true;
        };
        // One that opened before all that is held belongs to a page of history.
        let from = candles.partition_point(|candle| candle.0 < first);
        let fresh = &candles[from..];
        let same_times = fresh.len() >= self.rows.len()
            && self
                .rows
                .iter()
                .zip(fresh)
                .all(|(row, candle)| row.candle.0 == candle.0);
        if rewritten || !same_times {
            // After a gap nothing was rewritten: what a phone holds from before it is still true.
            let gap = self
                .rows
                .last()
                .zip(candles.first())
                .is_some_and(|(last, first)| last.candle.0 < first.0);
            self.begin(candles, !gap);
            return true;
        }
        let next = self.rev + 1;
        let mut changed = false;
        for (row, candle) in self.rows.iter_mut().zip(fresh) {
            if row.candle != *candle {
                *row = Row {
                    candle: *candle,
                    rev: next,
                };
                changed = true;
            }
        }
        for candle in &fresh[self.rows.len()..] {
            self.rows.push(Row {
                candle: *candle,
                rev: next,
            });
            changed = true;
        }
        if changed {
            self.rev = next;
        }
        self.trim();
        changed
    }

    fn begin(&mut self, candles: Vec<Candle>, reset: bool) {
        // Not a secret: it only has to be another than any before it.
        self.epoch = format!(
            "{:016x}",
            getrandom::u64().unwrap_or_else(|_| crate::clock::now_ms() as u64)
        );
        self.rev = 1;
        self.dropped = 0;
        self.reset = reset;
        self.rows = candles
            .into_iter()
            .map(|candle| Row { candle, rev: 1 })
            .collect();
        self.trim();
    }

    fn trim(&mut self) {
        let over = self.rows.len().saturating_sub(KEPT);
        for row in self.rows.drain(..over) {
            self.dropped = self.dropped.max(row.rev);
        }
    }

    /// What brings a phone that holds `have` up to date, and what it holds then. `None` before there are
    /// candles; `Some` with no candles when there is nothing new.
    pub(in crate::link) fn since(&self, sub: u32, have: Option<&Have>) -> Option<(ToPhone, Have)> {
        if self.rows.is_empty() {
            return None;
        }
        let holds = Have {
            epoch: self.epoch.clone(),
            rev: self.rev,
        };
        let from = have
            .filter(|have| {
                have.epoch == self.epoch && (self.dropped..=self.rev).contains(&have.rev)
            })
            .map(|have| have.rev);
        let day = self
            .rows
            .last()
            .and_then(|row| self.key.day_ms(row.candle.0));
        let candles = self
            .rows
            .iter()
            .filter(|row| from.is_none_or(|from| row.rev > from))
            .map(|row| row.candle)
            .collect();
        let message = match from {
            Some(from) => ToPhone::Update {
                sub,
                epoch: self.epoch.clone(),
                from,
                rev: self.rev,
                last: self.feed.last,
                day,
                candles,
            },
            None => ToPhone::Snapshot {
                sub,
                epoch: self.epoch.clone(),
                rev: self.rev,
                reset: self.reset,
                symbol: self.key.market.as_str().to_owned(),
                about: self.about.clone(),
                interval: wire::interval(self.key.timeframe).to_owned(),
                session: wire::session(self.key.market.session()).to_owned(),
                zone: self.key.zone().to_owned(),
                older: self.older,
                last: self.feed.last,
                day,
                candles,
            },
        };
        Some((message, holds))
    }

    /// Whether a phone that holds `have` has everything.
    pub(in crate::link) fn is_held(&self, have: &Have) -> bool {
        have.epoch == self.epoch && have.rev == self.rev
    }
}

#[cfg(test)]
pub(in crate::link) mod tests;
