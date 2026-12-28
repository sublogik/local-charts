//! What a venue says about one market's price, before the app turns it into a watchlist row.

use crate::market::session;
use crate::market::session::clock::{Hours, Phase};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VolumeKind {
    QuoteCurrency,
    Shares,
    /// Futures or option contracts.
    Contracts,
    Base,
}

/// When outside a stock's regular session an extended-hours price was traded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExtendedSession {
    /// Before the open.
    Pre,
    /// From the close to 20:00 New York.
    Post,
    /// The night between two days: after 20:00 New York and before 04:00, Sunday evening to Friday
    /// morning.
    Overnight,
}

/// A stock's latest price outside its regular session, beside the session it moved from. Only
/// there while that session is shut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtendedQuote {
    pub session: ExtendedSession,
    pub price: f64,
    pub timestamp_ms: i64,
    /// The close of the newest regular session before `price`.
    pub regular_close: f64,
    /// The close of the session before that one: what the regular session's change is from.
    pub previous_close: Option<f64>,
    /// When that regular session closed.
    pub regular_close_ms: i64,
}

impl ExtendedQuote {
    /// Whether the price is still of the break it was traded in at `now_ms`: no regular session
    /// has opened since the close it moves from. A price kept across one is yesterday's.
    pub fn holds_at(&self, now_ms: i64) -> bool {
        now_ms < session::next_open_ms(self.regular_close_ms)
    }

    /// A hidden tab may still hold its last IBKR quote at capture time.
    pub fn is_current_ibkr_trade(&self, now_ms: i64) -> bool {
        (0..=BrokerLevels::MAX_AGE_MS).contains(&now_ms.saturating_sub(self.timestamp_ms))
            && Hours::UsStock.phase(now_ms) == Phase::Extended(self.session)
    }

    /// Classify only timestamped realtime trades. The Gateway close tick has no date:
    /// after a regular session ends today only a confirmed bar of that session can
    /// supply the reference. The optional pair is (regular close instant, price).
    pub fn ibkr_trade(
        price: f64,
        traded_ms: i64,
        delivery: QuoteDelivery,
        previous_close_tick: Option<f64>,
        regular_bar: Option<(i64, f64)>,
        now_ms: i64,
    ) -> Option<Self> {
        if delivery.kind != MarketDataKind::Realtime
            || !valid_level(&price)
            || traded_ms > delivery.received_at_ms
            || delivery.received_at_ms > now_ms
            || now_ms.saturating_sub(traded_ms) > BrokerLevels::MAX_AGE_MS
        {
            return None;
        }
        let phase = Hours::UsStock.phase(traded_ms);
        let Phase::Extended(session) = phase else {
            return None;
        };
        if Hours::UsStock.phase(now_ms) != phase {
            return None;
        }
        let regular_close_ms = session::traded_until(traded_ms);
        let regular_close = regular_bar
            .filter(|(end, _)| *end == regular_close_ms)
            .map(|(_, price)| price)
            .filter(valid_level)
            .or_else(|| {
                previous_close_tick.filter(|tick| {
                    valid_level(tick)
                        && session::local_day(regular_close_ms) < session::local_day(traded_ms)
                })
            })?;
        Some(Self {
            session,
            price,
            timestamp_ms: traded_ms,
            regular_close,
            regular_close_ms,
            previous_close: None,
        })
    }

    /// The move from the regular close, as a price and in percent.
    pub fn change(&self) -> (f64, f64) {
        let change = self.price - self.regular_close;
        (change, change / self.regular_close * 100.0)
    }
}

/// The newest of one of the user's series that a price was made from: what tells a value just
/// published from one imported or corrected later.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OwnReading {
    /// The series' symbol, `CODE` or `CODE.FIELD`.
    pub series: String,
    /// When its newest value was published, or its forming candle last arrived.
    pub known_ms: i64,
    pub value: f64,
}

/// Which market-data mode the program delivered for a price stream.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MarketDataKind {
    #[default]
    Unknown,
    Realtime,
    Frozen,
    Delayed,
    DelayedFrozen,
}

impl MarketDataKind {
    pub fn is_delayed(self) -> bool {
        matches!(self, Self::Delayed | Self::DelayedFrozen)
    }
}

/// The feed and local arrival time of a broker quote. The trade time is independent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuoteDelivery {
    pub kind: MarketDataKind,
    pub received_at_ms: i64,
}

/// The sides and reference actually supplied in one Gateway snapshot. A missing side
/// stays missing. Arrival describes this snapshot, never the time of a trade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrokerLevels {
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    pub previous_close: Option<f64>,
    pub delivery: QuoteDelivery,
}

impl BrokerLevels {
    pub const MAX_AGE_MS: i64 = 60_000;

    /// The previous close with the New York day it is the reference of, in days since the epoch.
    /// The program sends it without a date, and from the bell to midnight it can be that day's own
    /// close already: only what came before the bell of a trading day is surely the session's
    /// before it.
    pub fn dated_previous_close(&self) -> Option<(i64, f64)> {
        let at = self.delivery.received_at_ms;
        let day = session::local_day(at);
        (session::is_trading_day(day) && at < session::close_ms(day))
            .then_some((day, self.previous_close?))
    }

    pub fn new(
        bid: Option<f64>,
        ask: Option<f64>,
        previous_close: Option<f64>,
        delivery: QuoteDelivery,
    ) -> Option<Self> {
        if !matches!(
            delivery.kind,
            MarketDataKind::Realtime | MarketDataKind::Delayed
        ) {
            return None;
        }
        let mut bid = bid.filter(valid_level);
        let mut ask = ask.filter(valid_level);
        let previous_close = previous_close.filter(valid_level);
        if matches!((bid, ask), (Some(b), Some(a)) if b > a) {
            // A crossed pair can arrive while one side changes. Wait for the next round.
            (bid, ask) = (None, None);
        }
        (bid.is_some() || ask.is_some() || previous_close.is_some()).then_some(Self {
            bid,
            ask,
            previous_close,
            delivery,
        })
    }

    /// A new phase requires a fresh snapshot even inside the usual quote lifetime.
    pub fn current_at(self, now_ms: i64) -> bool {
        let received = self.delivery.received_at_ms;
        matches!(
            self.delivery.kind,
            MarketDataKind::Realtime | MarketDataKind::Delayed
        ) && (0..=Self::MAX_AGE_MS).contains(&now_ms.saturating_sub(received))
            && Hours::UsStock.phase(received) == Hours::UsStock.phase(now_ms)
    }
}

fn valid_level(value: &f64) -> bool {
    value.is_finite() && *value > 0.0
}

/// A provider's answer for one market, before it becomes a row value. Mirrors the
/// Swift `SourceQuote`: only what the quote endpoints really return.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceQuote {
    pub price: f64,
    pub previous_day_price: Option<f64>,
    pub volume_24h: Option<f64>,
    pub volume_kind: Option<VolumeKind>,
    pub timestamp_ms: Option<i64>,
    /// `timestamp_ms` is when the source answered, not when `price` was traded, which may be long
    /// before (Bitstamp's ticker). The price is shown, and no price alert judges it by that time.
    pub trade_time_unknown: bool,
    /// Present when the broker reports its feed mode, including an unconfirmed mode.
    pub delivery: Option<QuoteDelivery>,
    /// Shared across quote-book readers. Other markets allocate no level records.
    pub broker_levels: Option<std::sync::Arc<BrokerLevels>>,
    /// The price outside the regular session, from a source whose markets have one.
    pub extended: Option<ExtendedQuote>,
    /// The source says the market is shut, so the price is its last one. False where a source
    /// says nothing: its sessions are then known by [`crate::DataSource::market_grid`].
    pub market_closed: bool,
    /// The source delivered this quote from a delayed feed (for example IBKR's delayed market
    /// data when the account has no real-time subscription), so it must not be presented as live.
    pub delayed: bool,
    /// `price` is only the previous session's close (no current trade has arrived, e.g. IBKR
    /// sent only `Close` / `DelayedClose`), so it must not act as a live trade during an open
    /// session.
    pub previous_close_only: bool,
    /// For a formula made with the user's own series: the newest of each. Empty everywhere else.
    pub own: Vec<OwnReading>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRIDAY: i64 = 20_770; // 2026-11-13
    fn realtime(at: i64) -> QuoteDelivery {
        QuoteDelivery {
            kind: MarketDataKind::Realtime,
            received_at_ms: at,
        }
    }

    #[test]
    fn a_gateway_trade_needs_its_own_time_and_a_matching_regular_close() {
        let close = session::close_ms(FRIDAY);
        let post = close + 2_000;
        let trade =
            |bar| ExtendedQuote::ibkr_trade(201.0, post, realtime(post), Some(177.0), bar, post);
        assert!(trade(None).is_none(), "today's closing price is unknown");
        assert!(trade(Some((session::close_ms(FRIDAY - 1), 178.0))).is_none());
        let actual = trade(Some((close, 200.0))).expect("completed regular bar");
        assert_eq!(actual.session, ExtendedSession::Post);
        assert_eq!(actual.regular_close_ms, close);
        assert_eq!(actual.change(), (1.0, 0.5));
        assert!(!actual.is_current_ibkr_trade(post + BrokerLevels::MAX_AGE_MS + 1));
        let monday = FRIDAY + 3;
        for (at, expected) in [
            (session::night_open_ms(monday), ExtendedSession::Overnight),
            (
                session::local_instant(monday, session::PRE_MARKET_MS),
                ExtendedSession::Pre,
            ),
        ] {
            let quote = ExtendedQuote::ibkr_trade(
                202.0,
                at,
                realtime(at + 300),
                Some(200.0),
                None,
                at + 400,
            )
            .expect("the preceding regular close remains Friday's");
            assert_eq!((quote.session, quote.timestamp_ms), (expected, at));
            assert_eq!(quote.regular_close_ms, close);
        }
        // The Friday after US Thanksgiving closes at 13:00 ET.
        let early = session::close_ms(FRIDAY + 14);
        assert_eq!(
            early,
            session::local_instant(FRIDAY + 14, session::EARLY_CLOSE_MS)
        );
        let quote = ExtendedQuote::ibkr_trade(
            200.0,
            early + 1_000,
            realtime(early + 1_000),
            None,
            Some((early, 198.0)),
            early + 1_500,
        )
        .expect("postmarket on an early close");
        assert_eq!(quote.session, ExtendedSession::Post);
    }

    #[test]
    fn delayed_stale_future_and_out_of_session_prints_are_not_live_extended_trades() {
        let open = session::open_ms(FRIDAY);
        let at = open - 30_000;
        for kind in [
            MarketDataKind::Unknown,
            MarketDataKind::Frozen,
            MarketDataKind::Delayed,
            MarketDataKind::DelayedFrozen,
        ] {
            let delivery = QuoteDelivery {
                kind,
                ..realtime(at)
            };
            assert!(
                ExtendedQuote::ibkr_trade(201.0, at, delivery, Some(200.0), None, at).is_none()
            );
        }
        for (trade, receipt, now) in [
            (at - 61_000, at, at),
            (at + 1, at, at + 1),
            (at, at + 1, at),
            (at, at, open),
            (open, open, open),
            (open + 86_400_000, open + 86_400_000, open + 86_400_000),
        ] {
            assert!(
                ExtendedQuote::ibkr_trade(201.0, trade, realtime(receipt), Some(200.0), None, now)
                    .is_none()
            );
        }
        assert!(
            ExtendedQuote::ibkr_trade(201.0, at, realtime(at), Some(f64::NAN), None, at).is_none()
        );
    }

    #[test]
    fn level_sides_are_optional_and_invalid_pairs_cannot_be_shown() {
        let now = session::open_ms(FRIDAY) - 1;
        let delivery = realtime(now);
        let bid = BrokerLevels::new(Some(2.0), Some(-1.0), None, delivery).unwrap();
        assert_eq!(
            (bid.bid, bid.ask, bid.previous_close),
            (Some(2.0), None, None)
        );
        assert!(bid.current_at(now));
        assert!(!bid.current_at(now + 1), "pre-market to regular boundary");
        assert!(BrokerLevels::new(Some(2.0), Some(1.0), None, delivery).is_none());
        let reference = BrokerLevels::new(Some(2.0), Some(1.0), Some(1.5), delivery).unwrap();
        assert_eq!(
            (reference.bid, reference.ask, reference.previous_close),
            (None, None, Some(1.5))
        );
        assert!(BrokerLevels::new(Some(f64::NAN), None, Some(0.0), delivery).is_none());
    }
}
