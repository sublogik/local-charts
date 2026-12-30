//! A quote line is an ordered set of independent fields. A size update
//! doesn't make the last trade new. Changing feed cannot promote old prices.
use crate::model::futures::{Contract, Feed, Quote, Reference, Sample, Trend, valid_price};
use ibapi::contracts::tick_types::TickType::{self, *};
use ibapi::market_data::{MarketDataType, QuoteSide, realtime::TickTypes};

#[derive(Default)]
pub(super) struct Tape {
    pub(super) quote: Quote,
    // Some gateways report the clock before the price. Consume it once.
    pending_clock: Option<Sample<i64>>,
    received_last: Option<i64>,
}

impl Tape {
    pub(super) fn read(&mut self, month: &Contract, tick: TickTypes, now: i64) -> bool {
        let (kind, value, size) = match tick {
            TickTypes::MarketDataType(kind) => {
                return self.feed(match kind {
                    MarketDataType::Realtime => Feed::Live,
                    MarketDataType::Frozen => Feed::Frozen,
                    MarketDataType::Delayed => Feed::Delayed,
                    MarketDataType::DelayedFrozen => Feed::DelayedFrozen,
                    MarketDataType::Unknown(_) => Feed::Unknown,
                });
            }
            TickTypes::Price(p) => (p.tick_type, p.price, None),
            TickTypes::PriceSize(p) => (p.price_tick_type, p.price, Some(p.size)),
            TickTypes::Size(s) => (s.tick_type, s.size, None),
            TickTypes::Generic(g) => (g.tick_type, g.value, None),
            TickTypes::String(s) if matches!(s.tick_type, LastTimestamp | DelayedLastTimestamp) => {
                self.classify(s.tick_type);
                let time = s
                    .value
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .and_then(|v| v.checked_mul(1000))
                    .filter(|v| *v > 0 && *v <= now);
                self.clock(time, now);
                return true;
            }
            _ => return false,
        };
        let classified = self.classify(kind);
        let q = &mut self.quote;
        let price = || {
            let size = size.unwrap_or_default();
            (valid_price(value)
                && valid_price(size)
                && size >= 0.0
                && QuoteSide::new(value, size).is_some())
            .then_some(Sample::new(value, now))
        };
        match kind {
            Bid | DelayedBid => q.bid = price(),
            Ask | DelayedAsk => q.ask = price(),
            Last | DelayedLast => {
                q.last = price();
                q.trade_time_known = false;
                self.received_last = q.last.map(|_| now);
                if let Some(clock) = self.pending_clock.take().filter(|c| paired(c.at_ms, now)) {
                    self.clock(Some(clock.value), now);
                }
            }
            BidSize | DelayedBidSize => return classified | cleared(&mut q.bid, value),
            AskSize | DelayedAskSize => return classified | cleared(&mut q.ask, value),
            LastSize | DelayedLastSize if cleared(&mut q.last, value) => {
                self.received_last = None;
                q.trade_time_known = false;
            }
            Volume | DelayedVolume => q.volume = count(value, now),
            FuturesOpenInterest | OpenInterest => q.open_interest = count(value, now),
            Close | DelayedClose => {
                // Tick 9 isn't flagged as final. Never advertise a settlement
                // or carry this reference into the next exchange session.
                q.reference = month
                    .hours
                    .display_day(now)
                    .filter(|_| {
                        valid_price(value)
                            && value != -1.0
                            && value != 0.0
                            && month.terms.magnifier.is_none_or(|m| value != -f64::from(m))
                    })
                    .map(|day| Sample::new((day, Reference::PreviousClose(value)), now));
            }
            _ => return classified,
        }
        true
    }

    fn feed(&mut self, feed: Feed) -> bool {
        if feed == self.quote.feed {
            return false;
        }
        // OI can precede the first delayed tick. An unclassified price,
        // on the other hand, must not turn live with a later status.
        let keep_interest = self.quote.feed == Feed::Unknown;
        let interest = self.quote.open_interest;
        *self = Self::default();
        if keep_interest {
            self.quote.open_interest = interest;
        }
        self.quote.feed = feed;
        true
    }

    fn classify(&mut self, kind: TickType) -> bool {
        if matches!(
            kind,
            DelayedBid
                | DelayedAsk
                | DelayedLast
                | DelayedClose
                | DelayedVolume
                | DelayedLastTimestamp
                | DelayedBidSize
                | DelayedAskSize
                | DelayedLastSize
        ) {
            return self.feed(match self.quote.feed {
                Feed::Frozen | Feed::DelayedFrozen => Feed::DelayedFrozen,
                _ => Feed::Delayed,
            });
        }
        false
    }

    fn clock(&mut self, time: Option<i64>, now: i64) {
        self.pending_clock = None;
        let Some(at_ms) = time else { return };
        if let Some(received) = self.received_last.take()
            && paired(received, now)
            && let Some(last) = &mut self.quote.last
        {
            if let Some(previous) = self.quote.trend.points().last()
                && at_ms < previous.at_ms
            {
                // A replay cannot move the last trade backwards.
                *last = *previous;
                self.quote.trade_time_known = true;
                return;
            }
            last.at_ms = at_ms;
            self.quote.trade_time_known = true;
            let mut points = self.quote.trend.points().to_vec();
            points.push(*last);
            self.quote.trend = Trend::new(points);
        } else {
            self.pending_clock = Some(Sample::new(at_ms, now));
        }
    }
}

fn paired(earlier: i64, now: i64) -> bool {
    (0..=1_000).contains(&now.saturating_sub(earlier))
}

fn cleared(side: &mut Option<Sample<f64>>, size: f64) -> bool {
    side.take_if(|s| !valid_price(size) || size < 0.0 || QuoteSide::new(s.value, size).is_none())
        .is_some()
}

fn count(value: f64, now: i64) -> Option<Sample<u64>> {
    quantity(value).map(|n| Sample::new(n, now))
}

pub(super) fn quantity(value: f64) -> Option<u64> {
    ((0.0..9_007_199_254_740_992.0).contains(&value) && value.fract() == 0.0)
        .then_some(value as u64)
}
